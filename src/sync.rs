use crate::forgejo::{ForgejoClient, RepoSummary};
use crate::llm::{LlmClient, RepoContext};

const HIDE_TOPIC: &str = "hide";
const REFRESH_TOPIC: &str = "ai-refresh";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub scanned: usize,
    pub updated: usize,
    pub skipped: usize,
    pub failed: usize,
}

fn has_topic(topics: &[String], needle: &str) -> bool {
    topics.iter().any(|t| t.trim().eq_ignore_ascii_case(needle))
}

pub fn is_candidate(repo: &RepoSummary) -> bool {
    if repo.private || repo.internal || repo.fork || repo.archived {
        return false;
    }
    if has_topic(&repo.topics, HIDE_TOPIC) {
        return false;
    }
    repo.description.trim().is_empty() || has_topic(&repo.topics, REFRESH_TOPIC)
}

pub fn merge_topics(existing: &[String], generated: &[String]) -> Vec<String> {
    let mut merged = Vec::with_capacity(existing.len() + generated.len());
    let mut push_unique = |raw: &str, block_hide: bool| {
        let tag = raw.trim().to_ascii_lowercase();
        if tag.is_empty() || tag == REFRESH_TOPIC || (block_hide && tag == HIDE_TOPIC) {
            return;
        }
        if !merged.contains(&tag) {
            merged.push(tag);
        }
    };

    for tag in existing {
        push_unique(tag, false);
    }
    for tag in generated {
        push_unique(tag, true);
    }
    merged
}

pub async fn run_sync(
    forgejo: &ForgejoClient,
    llm: &LlmClient,
    owner: &str,
    dry_run: bool,
) -> Result<SyncReport, String> {
    let repos = forgejo.list_public_repos(owner).await?;
    let mut report = SyncReport {
        scanned: repos.len(),
        ..Default::default()
    };

    for repo in &repos {
        if !is_candidate(repo) {
            report.skipped += 1;
            tracing::debug!(repo = %repo.name, "skipping repo");
            continue;
        }

        match sync_repo(forgejo, llm, repo, dry_run).await {
            Ok(()) => report.updated += 1,
            Err(err) => {
                report.failed += 1;
                tracing::error!(repo = %repo.name, error = %err, "failed to sync repo");
            }
        }
    }

    Ok(report)
}

async fn sync_repo(
    forgejo: &ForgejoClient,
    llm: &LlmClient,
    repo: &RepoSummary,
    dry_run: bool,
) -> Result<(), String> {
    let readme = forgejo.get_readme(&repo.owner, &repo.name).await?;
    let root_entries = forgejo.list_root_entries(&repo.owner, &repo.name).await?;
    let ctx = RepoContext {
        name: &repo.name,
        language: &repo.language,
        root_entries: &root_entries,
        readme: readme.as_deref(),
    };

    let meta = llm.generate(&ctx).await?;
    let merged_topics = merge_topics(&repo.topics, &meta.topics);

    if dry_run {
        tracing::info!(
            repo = %repo.name,
            description = %meta.description,
            topics = ?merged_topics,
            "dry-run: would update repo"
        );
        return Ok(());
    }

    forgejo
        .update_description(&repo.owner, &repo.name, &meta.description)
        .await?;
    forgejo
        .update_topics(&repo.owner, &repo.name, &merged_topics)
        .await?;

    tracing::info!(
        repo = %repo.name,
        description = %meta.description,
        topics = ?merged_topics,
        "updated repo metadata"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_repo() -> RepoSummary {
        RepoSummary {
            owner: "nik".to_string(),
            name: "demo".to_string(),
            description: String::new(),
            topics: Vec::new(),
            language: "Rust".to_string(),
            private: false,
            internal: false,
            fork: false,
            archived: false,
        }
    }

    #[test]
    fn is_candidate_filters_private_internal_fork_archived_hide_and_already_described() {
        let mut private = base_repo();
        private.private = true;
        assert!(!is_candidate(&private));

        let mut internal = base_repo();
        internal.internal = true;
        assert!(!is_candidate(&internal));

        let mut fork = base_repo();
        fork.fork = true;
        assert!(!is_candidate(&fork));

        let mut archived = base_repo();
        archived.archived = true;
        assert!(!is_candidate(&archived));

        let mut hidden = base_repo();
        hidden.topics = vec!["hide".to_string()];
        assert!(!is_candidate(&hidden));

        let mut hidden_with_refresh = base_repo();
        hidden_with_refresh.topics = vec!["hide".to_string(), "ai-refresh".to_string()];
        assert!(!is_candidate(&hidden_with_refresh));

        let mut described = base_repo();
        described.description = "Already documented tool.".to_string();
        described.topics = vec!["rust".to_string()];
        assert!(!is_candidate(&described));
    }

    #[test]
    fn is_candidate_selects_empty_description_or_ai_refresh_topic() {
        let empty = base_repo();
        assert!(is_candidate(&empty));

        let mut whitespace = base_repo();
        whitespace.description = "   \t\n ".to_string();
        assert!(is_candidate(&whitespace));

        let mut refresh = base_repo();
        refresh.description = "Old description.".to_string();
        refresh.topics = vec!["rust".to_string(), "ai-refresh".to_string()];
        assert!(is_candidate(&refresh));
    }

    #[test]
    fn merge_topics_preserves_manual_tags_and_removes_ai_refresh() {
        let existing = vec![
            "homelab".to_string(),
            "ai-refresh".to_string(),
            "rust".to_string(),
        ];
        let generated = vec![
            "rust".to_string(),
            "cli".to_string(),
            "devops".to_string(),
            "hide".to_string(),
            "ai-refresh".to_string(),
        ];

        let merged = merge_topics(&existing, &generated);
        assert_eq!(merged, vec!["homelab", "rust", "cli", "devops"]);
    }
}

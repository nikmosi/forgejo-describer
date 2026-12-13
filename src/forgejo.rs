use std::time::Duration;

use base64::Engine as _;
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;

use crate::config::SecretString;

const PAGE_LIMIT: usize = 50;
const MAX_README_BYTES: usize = 8192;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = "forgejo-describer/0.1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSummary {
    pub owner: String,
    pub name: String,
    pub description: String,
    pub topics: Vec<String>,
    pub language: String,
    pub private: bool,
    pub internal: bool,
    pub fork: bool,
    pub archived: bool,
}

pub fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<ApiRepo>,
}

#[derive(Deserialize)]
struct ApiRepo {
    name: String,
    owner: ApiOwner,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    topics: Option<Vec<String>>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    private: Option<bool>,
    #[serde(default)]
    internal: Option<bool>,
    #[serde(default)]
    fork: Option<bool>,
    #[serde(default)]
    archived: Option<bool>,
}

#[derive(Deserialize)]
struct ApiOwner {
    login: String,
}

#[derive(Deserialize)]
struct ContentResponse {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct RootEntry {
    name: String,
}

pub struct ForgejoClient {
    base_url: String,
    token: Option<SecretString>,
    // Separate clients enforce the anonymous-read / authenticated-write boundary.
    anon_client: reqwest::Client,
    write_client: reqwest::Client,
}

impl ForgejoClient {
    pub fn new(base_url: String, token: Option<SecretString>) -> Result<Self, String> {
        let build_client = || {
            reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .timeout(REQUEST_TIMEOUT)
                .build()
                .map_err(|e| format!("failed to build HTTP client: {e}"))
        };

        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
            anon_client: build_client()?,
            write_client: build_client()?,
        })
    }

    fn require_token(&self) -> Result<&SecretString, String> {
        self.token
            .as_ref()
            .ok_or_else(|| "missing Forgejo token for write operation".to_string())
    }

    pub async fn list_public_repos(&self, owner: &str) -> Result<Vec<RepoSummary>, String> {
        let mut results = Vec::new();
        let mut page = 1u32;

        loop {
            let url = format!("{}/api/v1/repos/search", self.base_url);
            let resp = self
                .anon_client
                .get(&url)
                .query(&[
                    ("page", page.to_string()),
                    ("limit", PAGE_LIMIT.to_string()),
                ])
                .send()
                .await
                .map_err(|e| format!("GET /api/v1/repos/search failed: {e}"))?;

            let status = resp.status();
            if !status.is_success() {
                return Err(format!("GET /api/v1/repos/search returned {status}"));
            }

            let parsed: SearchResponse = resp
                .json()
                .await
                .map_err(|e| format!("failed to parse /api/v1/repos/search response: {e}"))?;

            let page_len = parsed.data.len();
            for repo in parsed.data {
                if repo.owner.login.eq_ignore_ascii_case(owner) {
                    results.push(RepoSummary {
                        owner: repo.owner.login,
                        name: repo.name,
                        description: repo.description.unwrap_or_default(),
                        topics: repo.topics.unwrap_or_default(),
                        language: repo.language.unwrap_or_default(),
                        private: repo.private.unwrap_or(false),
                        internal: repo.internal.unwrap_or(false),
                        fork: repo.fork.unwrap_or(false),
                        archived: repo.archived.unwrap_or(false),
                    });
                }
            }

            if page_len < PAGE_LIMIT {
                break;
            }
            page += 1;
        }

        Ok(results)
    }

    pub async fn get_readme(&self, owner: &str, repo: &str) -> Result<Option<String>, String> {
        for filename in ["README.md", "readme.md"] {
            let url = format!(
                "{}/api/v1/repos/{owner}/{repo}/contents/{filename}",
                self.base_url
            );
            let resp = self
                .anon_client
                .get(&url)
                .send()
                .await
                .map_err(|e| format!("GET {filename} for {owner}/{repo} failed: {e}"))?;

            if resp.status() == StatusCode::NOT_FOUND {
                continue;
            }
            if !resp.status().is_success() {
                return Err(format!(
                    "GET {filename} for {owner}/{repo} returned {}",
                    resp.status()
                ));
            }

            let parsed: ContentResponse = resp
                .json()
                .await
                .map_err(|e| format!("failed to parse {filename} for {owner}/{repo}: {e}"))?;

            let Some(encoded) = parsed.content else {
                return Ok(None);
            };
            let cleaned: String = encoded.chars().filter(|c| *c != '\n' && *c != '\r').collect();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&cleaned)
                .map_err(|e| format!("failed to decode base64 {filename} for {owner}/{repo}: {e}"))?;
            let text = String::from_utf8_lossy(&bytes);
            return Ok(Some(truncate_utf8(&text, MAX_README_BYTES).to_string()));
        }

        Ok(None)
    }

    pub async fn list_root_entries(&self, owner: &str, repo: &str) -> Result<Vec<String>, String> {
        let url = format!("{}/api/v1/repos/{owner}/{repo}/contents", self.base_url);
        let resp = self
            .anon_client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("GET root contents for {owner}/{repo} failed: {e}"))?;

        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            return Err(format!(
                "GET root contents for {owner}/{repo} returned {}",
                resp.status()
            ));
        }

        let entries: Vec<RootEntry> = resp
            .json()
            .await
            .map_err(|e| format!("failed to parse root contents for {owner}/{repo}: {e}"))?;

        Ok(entries.into_iter().map(|e| e.name).collect())
    }

    pub async fn update_description(
        &self,
        owner: &str,
        repo: &str,
        description: &str,
    ) -> Result<(), String> {
        let token = self.require_token()?;
        let url = format!("{}/api/v1/repos/{owner}/{repo}", self.base_url);
        let resp = self
            .write_client
            .patch(&url)
            .header(AUTHORIZATION, format!("token {}", token.expose()))
            .json(&serde_json::json!({ "description": description }))
            .send()
            .await
            .map_err(|e| format!("PATCH description for {owner}/{repo} failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!(
                "PATCH description for {owner}/{repo} returned {}",
                resp.status()
            ));
        }

        Ok(())
    }

    pub async fn update_topics(
        &self,
        owner: &str,
        repo: &str,
        topics: &[String],
    ) -> Result<(), String> {
        let token = self.require_token()?;
        let url = format!("{}/api/v1/repos/{owner}/{repo}/topics", self.base_url);
        let resp = self
            .write_client
            .put(&url)
            .header(AUTHORIZATION, format!("token {}", token.expose()))
            .json(&serde_json::json!({ "topics": topics }))
            .send()
            .await
            .map_err(|e| format!("PUT topics for {owner}/{repo} failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!(
                "PUT topics for {owner}/{repo} returned {}",
                resp.status()
            ));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

    struct HeaderAbsent(&'static str);

    impl Match for HeaderAbsent {
        fn matches(&self, request: &Request) -> bool {
            !request.headers.contains_key(self.0)
        }
    }

    #[test]
    fn truncate_utf8_handles_multibyte_boundary() {
        let s = "Привет 🚀";
        // "Привет " is 13 bytes (6 * 2 + 1), "🚀" is 4 bytes (bytes 13..17).
        for max_bytes in 0..=s.len() + 2 {
            let truncated = truncate_utf8(s, max_bytes);
            assert!(truncated.len() <= max_bytes);
            assert!(s.starts_with(truncated));
        }
        // Inside 'П' (2 bytes): max_bytes = 1 -> ""
        assert_eq!(truncate_utf8(s, 1), "");
        // Inside '🚀' (starts at byte 13): max_bytes = 15 -> "Привет "
        assert_eq!(truncate_utf8(s, 15), "Привет ");
        // Full string
        assert_eq!(truncate_utf8(s, 17), s);
    }

    #[tokio::test]
    async fn get_requests_never_send_authorization_header() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/search"))
            .and(query_param("page", "1"))
            .and(query_param("limit", "50"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "data": [
                    {
                        "name": "demo",
                        "owner": { "login": "NikMosi" },
                        "description": "Demo repo",
                        "topics": ["rust", "cli"],
                        "language": "Rust",
                        "private": false,
                        "internal": false,
                        "fork": false,
                        "archived": false
                    },
                    {
                        "name": "other",
                        "owner": { "login": "someone-else" },
                        "description": "Ignored",
                        "topics": [],
                        "language": "Go",
                        "private": false,
                        "internal": false,
                        "fork": false,
                        "archived": false
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let encoded = base64::engine::general_purpose::STANDARD.encode("# Demo\nHello");
        let chunked = format!("{}\n{}", &encoded[..4], &encoded[4..]);

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/nikmosi/demo/contents/README.md"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content": chunked,
                "encoding": "base64"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/nikmosi/demo/contents"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                { "name": "Cargo.toml", "type": "file" },
                { "name": "src", "type": "dir" }
            ])))
            .expect(1)
            .mount(&server)
            .await;

        let client = ForgejoClient::new(server.uri(), Some(SecretString::new("tok")))
            .expect("client init");

        let repos = client
            .list_public_repos("nikmosi")
            .await
            .expect("list_public_repos");
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "demo");
        assert_eq!(repos[0].owner, "NikMosi");
        assert_eq!(repos[0].topics, vec!["rust", "cli"]);

        let readme = client
            .get_readme("nikmosi", "demo")
            .await
            .expect("get_readme");
        assert_eq!(readme.as_deref(), Some("# Demo\nHello"));

        let entries = client
            .list_root_entries("nikmosi", "demo")
            .await
            .expect("list_root_entries");
        assert_eq!(entries, vec!["Cargo.toml", "src"]);
    }

    #[tokio::test]
    async fn get_readme_returns_none_on_404() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/nikmosi/demo/contents/README.md"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/nikmosi/demo/contents/readme.md"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let client = ForgejoClient::new(server.uri(), None).expect("client init");
        let readme = client
            .get_readme("nikmosi", "demo")
            .await
            .expect("404 should return Ok(None)");
        assert_eq!(readme, None);
    }

    #[tokio::test]
    async fn write_requests_send_token_header() {
        let server = MockServer::start().await;

        Mock::given(method("PATCH"))
            .and(path("/api/v1/repos/nikmosi/demo"))
            .and(header("authorization", "token tok"))
            .and(body_json(json!({ "description": "Updated summary" })))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/api/v1/repos/nikmosi/demo/topics"))
            .and(header("authorization", "token tok"))
            .and(body_json(json!({ "topics": ["rust", "forgejo"] })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let client = ForgejoClient::new(server.uri(), Some(SecretString::new("tok")))
            .expect("client init");

        client
            .update_description("nikmosi", "demo", "Updated summary")
            .await
            .expect("update_description");

        client
            .update_topics(
                "nikmosi",
                "demo",
                &["rust".to_string(), "forgejo".to_string()],
            )
            .await
            .expect("update_topics");
    }

    #[tokio::test]
    async fn write_requests_fail_without_token() {
        let server = MockServer::start().await;
        let client = ForgejoClient::new(server.uri(), None).expect("client init");

        assert!(client
            .update_description("nikmosi", "demo", "desc")
            .await
            .is_err());
        assert!(client
            .update_topics("nikmosi", "demo", &["rust".to_string()])
            .await
            .is_err());
    }

    #[tokio::test]
    async fn list_public_repos_paginates_until_short_page() {
        let server = MockServer::start().await;

        let page1: Vec<_> = (0..50)
            .map(|i| {
                json!({
                    "name": format!("repo-{i}"),
                    "owner": { "login": if i == 0 { "nikmosi" } else { "other" } },
                    "description": "",
                    "topics": null,
                    "language": null,
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                })
            })
            .collect();

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/search"))
            .and(query_param("page", "1"))
            .and(query_param("limit", "50"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "data": page1
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/repos/search"))
            .and(query_param("page", "2"))
            .and(query_param("limit", "50"))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "data": [{
                    "name": "repo-final",
                    "owner": { "login": "nikmosi" },
                    "description": "Last",
                    "topics": ["git"],
                    "language": "Rust",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = ForgejoClient::new(server.uri(), None).expect("client init");
        let repos = client
            .list_public_repos("nikmosi")
            .await
            .expect("paginated list");
        let names: Vec<_> = repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["repo-0", "repo-final"]);
    }
}

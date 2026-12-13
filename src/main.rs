use std::process::ExitCode;

use forgejo_describer::config::Config;
use forgejo_describer::forgejo::ForgejoClient;
use forgejo_describer::llm::LlmClient;
use forgejo_describer::sync::run_sync;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    match run().await {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            tracing::error!(error = %err, "sync failed");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<usize, String> {
    let cfg = Config::from_env()?;
    let forgejo = ForgejoClient::new(cfg.forgejo_url, cfg.forgejo_token)?;
    let llm = LlmClient::new(cfg.llm_base_url, cfg.llm_api_key, cfg.llm_model)?;

    let report = run_sync(&forgejo, &llm, &cfg.forgejo_owner, cfg.dry_run).await?;
    tracing::info!(
        scanned = report.scanned,
        updated = report.updated,
        skipped = report.skipped,
        failed = report.failed,
        dry_run = cfg.dry_run,
        "sync complete"
    );

    Ok(report.failed)
}

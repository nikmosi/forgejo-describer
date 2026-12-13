use base64::Engine as _;
use serde_json::json;
use wiremock::matchers::{body_json, body_string_contains, header, method, path, query_param};
use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

use forgejo_describer::config::SecretString;
use forgejo_describer::forgejo::ForgejoClient;
use forgejo_describer::llm::LlmClient;
use forgejo_describer::sync::run_sync;

struct HeaderAbsent(&'static str);

impl Match for HeaderAbsent {
    fn matches(&self, request: &Request) -> bool {
        !request.headers.contains_key(self.0)
    }
}

fn llm_response(description: &str, topics: &[&str]) -> serde_json::Value {
    let content = json!({
        "description": description,
        "topics": topics,
    })
    .to_string();
    json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": content
            }
        }]
    })
}

#[tokio::test]
async fn sync_updates_empty_and_refresh_repos_and_skips_hidden() {
    let forgejo_server = MockServer::start().await;
    let llm_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/search"))
        .and(query_param("page", "1"))
        .and(query_param("limit", "50"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "data": [
                {
                    "name": "no-readme-repo",
                    "owner": { "login": "nik" },
                    "description": "",
                    "topics": [],
                    "language": "Rust",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                },
                {
                    "name": "refresh-repo",
                    "owner": { "login": "nik" },
                    "description": "Stale description.",
                    "topics": ["homelab", "ai-refresh"],
                    "language": "Go",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                },
                {
                    "name": "hidden-repo",
                    "owner": { "login": "nik" },
                    "description": "",
                    "topics": ["hide"],
                    "language": "Python",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                },
                {
                    "name": "already-done",
                    "owner": { "login": "nik" },
                    "description": "Already described.",
                    "topics": ["cli"],
                    "language": "Rust",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                }
            ]
        })))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    // no-readme-repo: README.md and readme.md both return 404 (anonymous GET)
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/no-readme-repo/contents/README.md"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/no-readme-repo/contents/readme.md"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/no-readme-repo/contents"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "Cargo.toml" },
            { "name": "src" }
        ])))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    // refresh-repo: has README.md (anonymous GET)
    let encoded_readme =
        base64::engine::general_purpose::STANDARD.encode("# refresh-repo\nK8s helper.");
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/refresh-repo/contents/README.md"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": encoded_readme,
            "encoding": "base64"
        })))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/refresh-repo/contents"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "go.mod" },
            { "name": "README.md" }
        ])))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    // LLM mocks
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer sk-test"))
        .and(body_string_contains("no-readme-repo"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(llm_response("Minimal Rust CLI utility.", &["rust", "cli"])),
        )
        .expect(1)
        .mount(&llm_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer sk-test"))
        .and(body_string_contains("refresh-repo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(llm_response(
            "Go helper for homelab Kubernetes clusters.",
            &["go", "k8s", "homelab"],
        )))
        .expect(1)
        .mount(&llm_server)
        .await;

    // Authenticated PATCH & PUT for no-readme-repo
    Mock::given(method("PATCH"))
        .and(path("/api/v1/repos/nik/no-readme-repo"))
        .and(header("authorization", "token forgejo-secret"))
        .and(body_json(json!({ "description": "Minimal Rust CLI utility." })))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v1/repos/nik/no-readme-repo/topics"))
        .and(header("authorization", "token forgejo-secret"))
        .and(body_json(json!({ "topics": ["rust", "cli"] })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    // Authenticated PATCH & PUT for refresh-repo (ai-refresh removed, homelab preserved)
    Mock::given(method("PATCH"))
        .and(path("/api/v1/repos/nik/refresh-repo"))
        .and(header("authorization", "token forgejo-secret"))
        .and(body_json(json!({ "description": "Go helper for homelab Kubernetes clusters." })))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v1/repos/nik/refresh-repo/topics"))
        .and(header("authorization", "token forgejo-secret"))
        .and(body_json(json!({ "topics": ["homelab", "go", "k8s"] })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    let forgejo = ForgejoClient::new(
        forgejo_server.uri(),
        Some(SecretString::new("forgejo-secret")),
    )
    .expect("forgejo client");
    let llm = LlmClient::new(
        format!("{}/v1", llm_server.uri()),
        SecretString::new("sk-test"),
        "gpt-4o-mini".to_string(),
    )
    .expect("llm client");

    let report = run_sync(&forgejo, &llm, "nik", false)
        .await
        .expect("run_sync should succeed");

    assert_eq!(report.scanned, 4);
    assert_eq!(report.updated, 2);
    assert_eq!(report.skipped, 2);
    assert_eq!(report.failed, 0);
}

#[tokio::test]
async fn sync_dry_run_makes_zero_write_calls() {
    let forgejo_server = MockServer::start().await;
    let llm_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/search"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "data": [{
                "name": "demo",
                "owner": { "login": "nik" },
                "description": "",
                "topics": [],
                "language": "Rust",
                "private": false,
                "internal": false,
                "fork": false,
                "archived": false
            }]
        })))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/demo/contents/README.md"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/demo/contents/readme.md"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/nik/demo/contents"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "Cargo.toml" }
        ])))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(llm_response("Dry-run summary.", &["rust", "cli"])),
        )
        .expect(1)
        .mount(&llm_server)
        .await;

    // Explicitly assert zero PATCH and PUT calls
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("PUT"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&forgejo_server)
        .await;

    let forgejo = ForgejoClient::new(forgejo_server.uri(), None).expect("forgejo client");
    let llm = LlmClient::new(
        format!("{}/v1", llm_server.uri()),
        SecretString::new("sk-test"),
        "gpt-4o-mini".to_string(),
    )
    .expect("llm client");

    let report = run_sync(&forgejo, &llm, "nik", true)
        .await
        .expect("dry-run sync should succeed");

    assert_eq!(report.scanned, 1);
    assert_eq!(report.updated, 1);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.failed, 0);
}

#[tokio::test]
async fn sync_continues_after_single_repo_failure() {
    let forgejo_server = MockServer::start().await;
    let llm_server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/v1/repos/search"))
        .and(HeaderAbsent("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "data": [
                {
                    "name": "flaky-repo",
                    "owner": { "login": "nik" },
                    "description": "",
                    "topics": [],
                    "language": "Rust",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                },
                {
                    "name": "healthy-repo",
                    "owner": { "login": "nik" },
                    "description": "",
                    "topics": [],
                    "language": "Python",
                    "private": false,
                    "internal": false,
                    "fork": false,
                    "archived": false
                }
            ]
        })))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    for repo in ["flaky-repo", "healthy-repo"] {
        Mock::given(method("GET"))
            .and(path(format!("/api/v1/repos/nik/{repo}/contents/README.md")))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&forgejo_server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/api/v1/repos/nik/{repo}/contents/readme.md")))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&forgejo_server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/api/v1/repos/nik/{repo}/contents")))
            .and(HeaderAbsent("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .expect(1)
            .mount(&forgejo_server)
            .await;
    }

    // First candidate LLM call fails with 500
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("flaky-repo"))
        .respond_with(ResponseTemplate::new(500).set_body_string("upstream error"))
        .expect(1)
        .mount(&llm_server)
        .await;

    // Second candidate LLM call succeeds
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("healthy-repo"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(llm_response("Python automation script.", &["python", "cli"])),
        )
        .expect(1)
        .mount(&llm_server)
        .await;

    // Only healthy-repo should be written
    Mock::given(method("PATCH"))
        .and(path("/api/v1/repos/nik/healthy-repo"))
        .and(header("authorization", "token tok"))
        .and(body_json(json!({ "description": "Python automation script." })))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&forgejo_server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v1/repos/nik/healthy-repo/topics"))
        .and(header("authorization", "token tok"))
        .and(body_json(json!({ "topics": ["python", "cli"] })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&forgejo_server)
        .await;

    let forgejo =
        ForgejoClient::new(forgejo_server.uri(), Some(SecretString::new("tok"))).expect("forgejo");
    let llm = LlmClient::new(
        format!("{}/v1", llm_server.uri()),
        SecretString::new("sk-test"),
        "gpt-4o-mini".to_string(),
    )
    .expect("llm");

    let report = run_sync(&forgejo, &llm, "nik", false)
        .await
        .expect("run_sync should complete despite single failure");

    assert_eq!(report.scanned, 2);
    assert_eq!(report.updated, 1);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.failed, 1);
}

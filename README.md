# `forgejo-describer`

Syncs missing repository descriptions and topics on Forgejo by summarizing each repository's README, languages, and root files with an OpenAI-compatible LLM.

## Configuration

| Variable | Description | Required |
|---|---|---|
| `FORGEJO_URL` | Base URL of the Forgejo instance (e.g. `https://git.xinfra.ru`) | Yes |
| `FORGEJO_OWNER` | Forgejo username whose public non-fork, non-archived repos are scanned | Yes |
| `FORGEJO_TOKEN` | Forgejo API token with repo write permission | When `DRY_RUN=false` |
| `LLM_BASE_URL` | OpenAI-compatible API base URL (e.g. `https://api.openai.com/v1`) | Yes |
| `LLM_API_KEY` | API key for the LLM endpoint | Yes |
| `LLM_MODEL` | Model identifier (e.g. `gpt-4o-mini`) | Yes |
| `DRY_RUN` | Log planned updates without writing to Forgejo (`true`/`1` or `false`) | No (`false`) |
| `RUST_LOG` | Tracing filter (`info`, `debug`, `warn`) | No (`info`) |

## Local Usage

```bash
cp .env.example .env
# Edit .env with your credentials
set -a && source .env && set +a
cargo run
```

## Kubernetes Deployment (Helm)

The CronJob chart lives in `helm/`. Provide credentials via an existing Kubernetes Secret (e.g. SOPS-encrypted in Flux):

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: forgejo-describer
type: Opaque
stringData:
  FORGEJO_TOKEN: "your-forgejo-token"
  LLM_BASE_URL: "https://api.openai.com/v1"
  LLM_API_KEY: "your-llm-api-key"
  LLM_MODEL: "gpt-4o-mini"
```

```bash
helm install forgejo-describer helm/ \
  --set existingSecret=forgejo-describer \
  --set env.forgejoUrl=http://forgejo-http.developer-tools.svc.cluster.local:3000 \
  --set env.forgejoOwner=nikmosi
```

## Versioning

```bash
uvx bump-my-version show
uvx bump-my-version bump patch
```

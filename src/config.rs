use std::fmt;

#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub forgejo_url: String,
    pub forgejo_owner: String,
    pub forgejo_token: Option<SecretString>,
    pub llm_base_url: String,
    pub llm_api_key: SecretString,
    pub llm_model: String,
    pub dry_run: bool,
}

impl Config {
    pub fn from_env_map(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let non_empty = |key: &str| {
            get(key).and_then(|v| {
                let trimmed = v.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            })
        };
        let require = |key: &str| {
            non_empty(key).ok_or_else(|| format!("missing required environment variable: {key}"))
        };

        let dry_run = non_empty("DRY_RUN")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false);

        let forgejo_url = require("FORGEJO_URL")?.trim_end_matches('/').to_string();
        let forgejo_owner = require("FORGEJO_OWNER")?;
        let forgejo_token = match non_empty("FORGEJO_TOKEN") {
            Some(tok) => Some(SecretString::new(tok)),
            None if dry_run => None,
            None => {
                return Err(
                    "missing required environment variable: FORGEJO_TOKEN (required when DRY_RUN is false)"
                        .to_string(),
                );
            }
        };
        let llm_base_url = require("LLM_BASE_URL")?.trim_end_matches('/').to_string();
        let llm_api_key = SecretString::new(require("LLM_API_KEY")?);
        let llm_model = require("LLM_MODEL")?;

        Ok(Self {
            forgejo_url,
            forgejo_owner,
            forgejo_token,
            llm_base_url,
            llm_api_key,
            llm_model,
            dry_run,
        })
    }

    pub fn from_env() -> Result<Self, String> {
        Self::from_env_map(|k| std::env::var(k).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn base_env() -> HashMap<&'static str, &'static str> {
        HashMap::from([
            ("FORGEJO_URL", "https://git.xinfra.ru"),
            ("FORGEJO_OWNER", "nik"),
            ("FORGEJO_TOKEN", "tok-secret"),
            ("LLM_BASE_URL", "https://api.openai.com/v1"),
            ("LLM_API_KEY", "sk-secret"),
            ("LLM_MODEL", "gpt-4o-mini"),
            ("DRY_RUN", "false"),
        ])
    }

    fn from_map(map: &HashMap<&str, &str>) -> Result<Config, String> {
        Config::from_env_map(|k| map.get(k).map(|v| (*v).to_string()))
    }

    #[test]
    fn secret_string_debug_redacts_value() {
        let secret = SecretString::new("sk-top-secret");
        let rendered = format!("{:?}", secret);
        assert!(!rendered.contains("sk-top-secret"));
        assert_eq!(rendered, "[REDACTED]");
    }

    #[test]
    fn config_requires_token_when_not_dry_run() {
        let mut env = base_env();
        env.remove("FORGEJO_TOKEN");
        env.insert("DRY_RUN", "false");
        assert!(from_map(&env).is_err());
    }

    #[test]
    fn config_allows_missing_token_when_dry_run() {
        let mut env = base_env();
        env.remove("FORGEJO_TOKEN");
        env.insert("DRY_RUN", "true");
        let cfg = from_map(&env).expect("dry run should allow missing FORGEJO_TOKEN");
        assert!(cfg.dry_run);
        assert!(cfg.forgejo_token.is_none());
    }

    #[test]
    fn config_trims_trailing_slashes_on_urls() {
        let mut env = base_env();
        env.insert("FORGEJO_URL", "https://git.xinfra.ru/");
        env.insert("LLM_BASE_URL", "https://api.openai.com/v1///");
        let cfg = from_map(&env).expect("valid config");
        assert_eq!(cfg.forgejo_url, "https://git.xinfra.ru");
        assert_eq!(cfg.llm_base_url, "https://api.openai.com/v1");
    }
}

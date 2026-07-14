use anyhow::{Context, Result};
use serde::Deserialize;
use std::{path::Path, time::Duration};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server_url: String,
    pub auth_token: String,
    pub poll_interval_seconds: u64,
    pub request_timeout_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: "http://192.168.1.100:9845".into(),
            auth_token: String::new(),
            poll_interval_seconds: 2,
            request_timeout_seconds: 3,
        }
    }
}

impl Config {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create {}", parent.display()))?;
            }
            std::fs::write(path, DEFAULT_CONFIG)
                .with_context(|| format!("failed to create {}", path.display()))?;
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let config: Self = toml::from_str(&raw)
            .with_context(|| format!("invalid configuration in {}", path.display()))?;
        anyhow::ensure!(
            config.poll_interval_seconds > 0,
            "poll interval must be positive"
        );
        anyhow::ensure!(
            config.request_timeout_seconds > 0,
            "request timeout must be positive"
        );
        Ok(config)
    }

    pub fn metrics_url(&self) -> String {
        format!("{}/v1/metrics", self.server_url.trim_end_matches('/'))
    }

    pub fn poll_interval(&self) -> Duration {
        Duration::from_secs(self.poll_interval_seconds)
    }

    pub fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.request_timeout_seconds)
    }
}

const DEFAULT_CONFIG: &str = r#"server_url = "http://192.168.1.100:9845"
auth_token = "change-me"
poll_interval_seconds = 2
request_timeout_seconds = 3
"#;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
pub struct Config {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub fetcher: FetcherConfig,
    /// Legacy bootstrap: only used if DB is empty on first run.
    #[serde(default)]
    pub groups: Vec<GroupConfig>,
    #[serde(default)]
    pub feeds: Vec<FeedConfig>,
}

#[derive(Debug, Deserialize)]
pub struct ServerConfig {
    pub bind: String,
    /// Used as Miniflux API token (X-Auth-Token / Basic auth password).
    pub api_key: String,
}

#[derive(Debug, Deserialize)]
pub struct DatabaseConfig {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct FetcherConfig {
    pub interval_minutes: u64,
    /// A FlareSolverr api, such as `http://127.0.0.1:8191/v1`, for article
    /// pages that refuse slurp or need their scripts run.
    #[serde(default)]
    pub flaresolverr_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GroupConfig {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct FeedConfig {
    pub url: String,
    pub group: String,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path)
            .with_context(|| format!("reading config from {}", path.display()))?;
        let config: Config = toml::from_str(&content)
            .with_context(|| format!("parsing config from {}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.server.api_key.is_empty() {
            bail!("server.api_key must not be empty");
        }
        // Validate legacy bootstrap references (only matters if sections present)
        if !self.feeds.is_empty() {
            let group_names: std::collections::HashSet<&str> =
                self.groups.iter().map(|g| g.name.as_str()).collect();
            for feed in &self.feeds {
                if !group_names.contains(feed.group.as_str()) {
                    bail!(
                        "feed '{}' references unknown group '{}'",
                        feed.url,
                        feed.group
                    );
                }
            }
        }
        Ok(())
    }
}

use anyhow::{bail, Result};
use tracing::info;

pub async fn save(
    client: &reqwest::Client,
    api_token: &str,
    url: &str,
    title: &str,
) -> Result<()> {
    let resp = client
        .get("https://api.pinboard.in/v1/posts/add")
        .query(&[
            ("auth_token", api_token),
            ("url", url),
            ("description", title),
            ("toread", "yes"),
            ("format", "json"),
        ])
        .send()
        .await?;

    let body: serde_json::Value = resp.json().await?;
    let result_code = body["result_code"].as_str().unwrap_or("");

    if result_code == "done" {
        info!(url, "saved to pinboard");
    } else {
        bail!("pinboard returned: {result_code}");
    }

    Ok(())
}

//! Fetches an article's page and extracts its readable content, for feeds
//! that only publish a summary.

use anyhow::{Context, Result, bail};
use dom_smoothie::Readability;
use std::time::Duration;
use url::Url;

/// Pages larger than this are not worth parsing for an article.
const MAX_PAGE_BYTES: usize = 5 * 1024 * 1024;

// many sites serve a stub or refuse outright without a browser-like agent.
const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; slurp/",
    env!("CARGO_PKG_VERSION"),
    "; +https://github.com/timcki/slurp)"
);

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build()?)
}

/// What a page yields: the article as HTML and the picture the page names
/// as its own (og:image and the like), which is often not in the article.
#[derive(Debug)]
pub struct Page {
    pub content: String,
    pub image: Option<String>,
}

/// Download `url` and return the article in it.
pub async fn fetch_content(client: &reqwest::Client, url: &str) -> Result<Page> {
    let parsed = Url::parse(url).with_context(|| format!("invalid entry url {url:?}"))?;
    // entry urls come from the feed, which we don't control.
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("unsupported url scheme {:?}", parsed.scheme());
    }

    let response = client.get(parsed).send().await?.error_for_status()?;
    if let Some(content_type) = response.headers().get("content-type")
        && let Ok(content_type) = content_type.to_str()
        && !content_type.contains("html")
    {
        bail!("not an html page: {content_type}");
    }
    if response.content_length().unwrap_or(0) > MAX_PAGE_BYTES as u64 {
        bail!("page is larger than {MAX_PAGE_BYTES} bytes");
    }
    // redirects may have moved us; relative links resolve against the end.
    let final_url = response.url().to_string();
    let body = response.bytes().await?;
    if body.len() > MAX_PAGE_BYTES {
        bail!("page is larger than {MAX_PAGE_BYTES} bytes");
    }
    let html = String::from_utf8_lossy(&body).into_owned();

    // parsing is cpu-bound and the document is not Send.
    tokio::task::spawn_blocking(move || extract(&html, &final_url)).await?
}

/// Extract the article from a page's HTML. `url` makes relative links and
/// image sources absolute.
pub fn extract(html: &str, url: &str) -> Result<Page> {
    let mut readability = Readability::new(html, Some(url), None)?;
    let article = readability.parse()?;
    let content = article.content.trim();
    if content.is_empty() {
        bail!("no article content found");
    }
    let image = article
        .image
        .as_deref()
        .and_then(|image| Url::parse(url).ok()?.join(image.trim()).ok())
        .filter(|image| matches!(image.scheme(), "http" | "https"))
        .map(|image| image.to_string());
    Ok(Page { content: content.to_string(), image })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_article_and_drops_the_chrome() {
        let paragraph = "<p>The second law of thermodynamics says that entropy \
            only ever grows, and a long enough wait turns every structure \
            into a thin, even haze of particles with nothing left to do.</p>";
        let html = format!(
            "<html><head><title>Brains</title>\
             <meta property=\"og:image\" content=\"/img/lead.jpg\"></head><body>\
             <nav><a href=\"/\">Home</a><a href=\"/about\">About</a></nav>\
             <article><h1>Brains</h1>{}<img src=\"/img/a.png\"></article>\
             <footer>Subscribe to our newsletter</footer></body></html>",
            paragraph.repeat(8)
        );
        let page = extract(&html, "https://example.com/post/1").unwrap();
        assert_eq!(page.image.as_deref(), Some("https://example.com/img/lead.jpg"));
        let content = page.content;
        assert!(content.contains("second law of thermodynamics"));
        assert!(!content.contains("Subscribe to our newsletter"));
        assert!(content.contains("https://example.com/img/a.png"));
    }

    #[tokio::test]
    async fn refuses_urls_that_are_not_web_pages() {
        let client = client().unwrap();
        assert!(fetch_content(&client, "file:///etc/passwd").await.is_err());
        assert!(fetch_content(&client, "not a url").await.is_err());
    }
}

//! Fetches an article's page and extracts its readable content, for feeds
//! that only publish a summary.

use anyhow::{Context, Result, bail};
use dom_smoothie::Readability;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, HeaderValue};
use std::time::Duration;
use url::Url;

/// Pages larger than this are not worth parsing for an article.
const MAX_PAGE_BYTES: usize = 5 * 1024 * 1024;

// many sites serve a stub or refuse outright without a browser-like agent.
// some let feed readers through by name, and slurp speaks Miniflux's api.
const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; slurp/",
    env!("CARGO_PKG_VERSION"),
    "; Miniflux; +https://github.com/timcki/slurp)"
);

pub fn client() -> Result<reqwest::Client> {
    // bot walls refuse a request that does not ask for a page like a
    // browser does.
    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
    );
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en"));
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .default_headers(headers)
        .build()?)
}

/// What a page yields: the article as HTML and the picture the page names
/// as its own (og:image and the like), which is often not in the article.
#[derive(Debug)]
pub struct Page {
    pub content: String,
    pub image: Option<String>,
}

/// Fetches articles' pages. Pages that refuse slurp, or that have no
/// article until their scripts run, can be asked of a FlareSolverr
/// instance, which loads them in a real browser.
#[derive(Clone)]
pub struct Crawler {
    client: reqwest::Client,
    solver: Option<Url>,
}

/// How long the solver may take over a page, and how long we wait for it.
const SOLVER_TIMEOUT: Duration = Duration::from_secs(60);
/// An article this short is likely the page's frame, with the text still to
/// be put in by its scripts.
const SOLVE_BELOW_WORDS: usize = 50;

impl Crawler {
    /// `solver` is the address of a FlareSolverr api, such as
    /// `http://127.0.0.1:8191/v1`.
    pub fn new(solver: Option<&str>) -> Result<Self> {
        let solver = solver
            .map(|url| Url::parse(url).with_context(|| format!("invalid solver url {url:?}")))
            .transpose()?;
        Ok(Self { client: client()?, solver })
    }

    /// Download `url` and return the article in it.
    pub async fn fetch(&self, url: &str) -> Result<Page> {
        let Some(solver) = &self.solver else {
            return fetch_content(&self.client, url).await;
        };
        // the article may only appear once the page's scripts run.
        let direct = match download(&self.client, url).await {
            Ok((html, final_url)) => parse(html, final_url).await,
            Err(e) if is_refusal(&e) => Err(e),
            Err(e) => return Err(e),
        };
        let short = match direct {
            Ok(page) if !is_bare(&page.content) => return Ok(page),
            Ok(page) => Ok(page),
            Err(e) => Err(e),
        };
        let solved = match solve(&self.client, solver, url).await {
            Ok((html, final_url)) => parse(html, final_url).await.context("page from the solver"),
            Err(e) => Err(e.context("the solver failed")),
        };
        match (short, solved) {
            (Ok(short), Ok(solved)) if word_count(&solved.content) <= word_count(&short.content) => Ok(short),
            (_, Ok(solved)) => Ok(solved),
            (Ok(short), Err(_)) => Ok(short),
            (Err(direct), Err(solved)) => Err(anyhow::anyhow!("{direct:#}; and {solved:#}")),
        }
    }
}

/// Whether a site turned the request away, as bot walls do, rather than
/// the page being missing or behind a login.
fn is_refusal(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(|e| e.status())
        .is_some_and(|status| matches!(status.as_u16(), 403 | 429 | 503))
}

/// Ask a FlareSolverr instance for the page at `url`, as its browser sees
/// it once any challenge is passed.
async fn solve(client: &reqwest::Client, solver: &Url, url: &str) -> Result<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Reply {
        status: String,
        #[serde(default)]
        message: String,
        solution: Option<Solution>,
    }
    #[derive(serde::Deserialize)]
    struct Solution {
        url: String,
        status: u16,
        response: String,
    }

    let request = serde_json::json!({
        "cmd": "request.get",
        "url": url,
        "maxTimeout": SOLVER_TIMEOUT.as_millis() as u64,
    });
    let reply = client
        .post(solver.clone())
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(request.to_string())
        // the browser gets its time, and the reply a little more.
        .timeout(SOLVER_TIMEOUT + Duration::from_secs(15))
        .send()
        .await?
        .bytes()
        .await?;
    let reply: Reply = serde_json::from_slice(&reply).context("unexpected reply from the solver")?;
    let solution = match reply.solution {
        Some(solution) if reply.status == "ok" => solution,
        _ => bail!("{}: {}", reply.status, reply.message),
    };
    if !(200..300).contains(&solution.status) {
        bail!("the page answered {}", solution.status);
    }
    if solution.response.len() > MAX_PAGE_BYTES {
        bail!("page is larger than {MAX_PAGE_BYTES} bytes");
    }
    Ok((solution.response, solution.url))
}

/// Download `url` and return the article in it.
pub async fn fetch_content(client: &reqwest::Client, url: &str) -> Result<Page> {
    let (html, final_url) = download(client, url).await?;
    parse(html, final_url).await
}

/// Download the page at `url`: its html, and where redirects left it.
async fn download(client: &reqwest::Client, url: &str) -> Result<(String, String)> {
    let parsed = check_url(url)?;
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
    Ok((String::from_utf8_lossy(&body).into_owned(), final_url))
}

/// An entry's address, if it is a web page's.
fn check_url(url: &str) -> Result<Url> {
    let parsed = Url::parse(url).with_context(|| format!("invalid entry url {url:?}"))?;
    // entry urls come from the feed, which we don't control.
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("unsupported url scheme {:?}", parsed.scheme());
    }
    Ok(parsed)
}

async fn parse(html: String, url: String) -> Result<Page> {
    // parsing is cpu-bound and the document is not Send.
    tokio::task::spawn_blocking(move || extract(&html, &url)).await?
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

/// Whether a piece of HTML is too short to be an article: a line, a link,
/// or a page's frame without the text its scripts put in.
pub fn is_bare(html: &str) -> bool {
    word_count(html) < SOLVE_BELOW_WORDS
}

/// How many words of text a piece of HTML holds, markup left out.
pub fn word_count(html: &str) -> usize {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.split_whitespace().count()
}

/// Whether what a feed published for an entry is only a part of the article
/// on its page: the page holds at least twice the words, and enough more
/// that a short post with a longer footer does not count.
pub fn is_summary_of(feed_content: &str, page_content: &str) -> bool {
    let feed = word_count(feed_content);
    let page = word_count(page_content);
    page >= feed * 2 && page >= feed + 150
}

/// Below this many words a feed's typical entry is a note or a teaser, not
/// a whole article.
const ARTICLE_WORDS: usize = 300;

/// How many words a feed's typical entry has: the median of `counts`.
pub fn typical_words(mut counts: Vec<usize>) -> usize {
    if counts.is_empty() {
        return 0;
    }
    counts.sort_unstable();
    counts[counts.len() / 2]
}

/// Whether an entry of `words` is a stub among entries that typically carry
/// `typical` words: the feed sends whole articles, just not this one. A feed
/// of notes or teasers has no stubs; whether to crawl it is decided apart.
pub fn is_stub(words: usize, typical: usize) -> bool {
    typical >= ARTICLE_WORDS && words * 4 < typical
}

/// Whether two addresses are on the same site: the same host, give or take
/// a `www.`, or one a subdomain of the other. A link blog or an aggregator
/// points at other people's pages, which must not replace its own words.
pub fn same_site(a: &str, b: &str) -> bool {
    fn host(url: &str) -> Option<String> {
        let host = Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
        Some(host.strip_prefix("www.").unwrap_or(&host).to_string())
    }
    match (host(a), host(b)) {
        (Some(a), Some(b)) => a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_words_without_markup() {
        assert_eq!(word_count("<p class=\"a b c\">one two</p><p>three</p>"), 3);
        assert_eq!(word_count(""), 0);
    }

    #[test]
    fn tells_a_summary_from_the_whole_article() {
        let teaser = "<p>A short teaser of the piece. Read more</p>";
        let article = "<p>word </p>".repeat(900);
        assert!(is_summary_of(teaser, &article));
        // the feed already carries the article.
        assert!(!is_summary_of(&article, &article));
        // a short post whose page adds little, e.g. a paywall's teaser.
        assert!(!is_summary_of(teaser, &"<p>word </p>".repeat(60)));
    }

    #[test]
    fn finds_the_stubs_among_whole_articles() {
        // a reading list that sends whole articles, and one it could not get.
        let typical = typical_words(vec![1596, 4343, 541, 15, 2974]);
        assert_eq!(typical, 1596);
        assert!(is_stub(15, typical));
        assert!(!is_stub(541, typical));
        // a link blog's notes and a link aggregator's one-liners are what
        // those feeds send, not stubs.
        assert!(!is_stub(40, typical_words(vec![120, 80, 40, 200, 60])));
        assert!(!is_stub(5, typical_words(vec![12, 9, 5, 14])));
        assert_eq!(typical_words(vec![]), 0);
    }

    #[test]
    fn knows_a_site_from_its_hosts() {
        assert!(same_site("https://www.example.com/a", "https://example.com/feed"));
        assert!(same_site("https://example.com/a", "https://feeds.example.com/rss"));
        assert!(!same_site("https://example.org/a", "https://news.ycombinator.com/"));
        assert!(!same_site("not a url", "https://example.com/"));
    }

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

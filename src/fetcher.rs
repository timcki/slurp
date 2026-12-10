use anyhow::Result;
use base64::Engine;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, broadcast};
use tokio::task::JoinSet;
use tracing::{info, warn};
use url::Url;

use crate::{db, extract};

fn resolve_url(base: &str, url: &str) -> Option<String> {
    Url::parse(url)
        .or_else(|_| Url::parse(base).and_then(|b| b.join(url)))
        .ok()
        .map(|u| u.to_string())
}

/// The picture a feed attaches to an entry outside its content: a
/// media:thumbnail first, else the first media:content or enclosure that is an
/// image. Podcast audio and video enclosures are not pictures.
pub fn entry_image(media: &[feed_rs::model::MediaObject]) -> Option<String> {
    let thumbnail = media
        .iter()
        .flat_map(|m| m.thumbnails.iter())
        .map(|t| t.image.uri.clone())
        .find(|uri| !uri.is_empty());
    thumbnail.or_else(|| {
        media
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|c| {
                let url = c.url.as_ref()?;
                let is_image = match &c.content_type {
                    Some(kind) => kind.ty().as_str() == "image",
                    None => {
                        let path = url.path().to_ascii_lowercase();
                        [".jpg", ".jpeg", ".png", ".webp", ".gif", ".avif"]
                            .iter()
                            .any(|ext| path.ends_with(ext))
                    }
                };
                is_image.then(|| url.to_string())
            })
            .next()
    })
}

/// Run the periodic fetch loop, also listening for manual refresh triggers.
pub async fn run(
    pool: SqlitePool,
    crawler: extract::Crawler,
    interval_minutes: u64,
    mut trigger_rx: broadcast::Receiver<Option<i64>>,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(interval_minutes * 60));

    loop {
        tokio::select! {
            _ = interval.tick() => {
                info!("starting periodic feed fetch cycle");
                if let Err(e) = fetch_all(&pool, &crawler).await {
                    warn!("periodic feed fetch cycle failed: {e:#}");
                }
            }
            Ok(trigger) = trigger_rx.recv() => {
                match trigger {
                    Some(feed_id) => {
                        info!(feed_id, "manual refresh triggered for single feed");
                        if let Err(e) = fetch_single(&pool, &crawler, feed_id).await {
                            warn!(feed_id, "manual feed refresh failed: {e:#}");
                        }
                    }
                    None => {
                        info!("manual refresh triggered for all feeds");
                        if let Err(e) = fetch_all(&pool, &crawler).await {
                            warn!("manual feed fetch cycle failed: {e:#}");
                        }
                    }
                }
            }
        }
    }
}

/// How many of a feed's entries are compared with their pages to decide
/// whether the feed only publishes summaries.
const PROBE_ENTRIES: usize = 3;
/// How many stored entries of a crawling feed get their page per fetch, so
/// that catching up on a long history is spread over many cycles.
const BACKFILL_PER_FETCH: i64 = 25;
/// How many stored entries, with the ones in the feed, tell what a feed's
/// typical entry is.
const TYPICAL_ENTRIES: i64 = 20;

/// What a feed published for an entry: its content, else its summary.
fn entry_content(entry: &feed_rs::model::Entry) -> &str {
    entry
        .content
        .as_ref()
        .and_then(|c| c.body.as_deref())
        .or_else(|| entry.summary.as_ref().map(|s| s.content.as_str()))
        .unwrap_or_default()
}

/// Fetch one feed now.
pub async fn fetch_single(pool: &SqlitePool, crawler: &extract::Crawler, feed_id: i64) -> Result<()> {
    let feed = db::get_single_feed_for_fetch(pool, feed_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("feed {feed_id} not found"))?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    fetch_feed(pool, &client, crawler, &feed).await
}

async fn fetch_all(pool: &SqlitePool, crawler: &extract::Crawler) -> Result<()> {
    let feeds = db::get_all_feeds(pool).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;

    let max_concurrent: usize = std::env::var("SLURP_FETCH_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);

    let semaphore = (max_concurrent != 0).then(|| Arc::new(Semaphore::new(max_concurrent)));

    let mut join_set = JoinSet::new();
    for feed in feeds {
        let pool = pool.clone();
        let client = client.clone();
        let crawler = crawler.clone();
        let semaphore = semaphore.clone();
        let permit = if let Some(sem) = semaphore {
            Some(sem.acquire_owned().await.expect("semaphore closed"))
        } else {
            None
        };

        join_set.spawn(async move {
            let _permit = permit;
            if let Err(e) = fetch_feed(&pool, &client, &crawler, &feed).await {
                warn!(feed_id = feed.id, url = %feed.url, "failed to fetch: {e:#}");
            }
        });
    }

    while let Some(result) = join_set.join_next().await {
        if let Err(e) = result {
            warn!("fetch task failed to join: {e}");
        }
    }

    Ok(())
}

async fn fetch_feed(
    pool: &SqlitePool,
    client: &reqwest::Client,
    crawler: &extract::Crawler,
    feed: &db::FetcherFeed,
) -> Result<()> {
    info!(feed_id = feed.id, url = %feed.url, "fetching");

    let response = client.get(&feed.url).send().await?.bytes().await?;
    let parsed = feed_rs::parser::parse(&response[..])?;

    let title = parsed.title.map(|t| t.content).unwrap_or_default();
    let site_url = parsed
        .links
        .iter()
        .find(|l| l.rel.as_deref() == Some("alternate"))
        .or_else(|| parsed.links.first())
        .map(|l| l.href.clone())
        .unwrap_or_default();

    db::upsert_feed_metadata(pool, feed.id, &title, &site_url).await?;

    // fetch favicon if missing
    if feed.favicon_id.is_none() {
        let icon_url = parsed
            .icon
            .map(|i| i.uri)
            .or_else(|| parsed.logo.map(|l| l.uri))
            .or_else(|| {
                if site_url.is_empty() {
                    None
                } else {
                    let base = site_url.trim_end_matches('/');
                    Some(format!("{base}/favicon.ico"))
                }
            });

        if let Some(url) = icon_url
            && let Some(resolved) = resolve_url(&feed.url, &url)
        {
            match fetch_favicon(client, &resolved).await {
                Ok(data) => {
                    let favicon_id = db::insert_favicon(pool, &data).await?;
                    db::set_feed_favicon(pool, feed.id, favicon_id).await?;
                }
                Err(e) => warn!(feed_id = feed.id, "favicon fetch failed: {e:#}"),
            }
        }
    }

    // a feed whose crawler setting nobody settled: compare what it publishes
    // for its newest entries with their pages. the pages are kept, so that
    // an entry probed here is not fetched again below.
    let mut pages: HashMap<String, extract::Page> = HashMap::new();
    let mut crawl = feed.crawler;
    let site = if site_url.is_empty() { feed.url.as_str() } else { site_url.as_str() };
    if !feed.crawler_decided {
        let mut probed = 0;
        let mut summaries = 0;
        for entry in &parsed.entries {
            if probed == PROBE_ENTRIES {
                break;
            }
            let Some(url) = entry.links.first().map(|l| l.href.clone()) else { continue };
            if !extract::same_site(&url, site) {
                continue;
            }
            let content = entry_content(entry);
            probed += 1;
            match crawler.fetch(&url).await {
                Ok(page) => {
                    if extract::is_summary_of(content, &page.content) {
                        summaries += 1;
                    }
                    pages.insert(url, page);
                }
                Err(e) => warn!(feed_id = feed.id, %url, "crawler probe failed: {e:#}"),
            }
        }
        // an empty feed is asked again once it has entries. one that links
        // elsewhere, or whose pages cannot be read, stays as it publishes.
        if !parsed.entries.is_empty() {
            crawl = summaries * 2 > probed;
            info!(feed_id = feed.id, probed, summaries, crawl, "decided whether to crawl");
            db::decide_feed_crawler(pool, feed.id, crawl).await?;
        }
    }

    // a feed that does not crawl may still carry the whole article of each
    // page it links to, and only a link when it could not get one. those
    // stubs get their page. the feed's own pages are the crawler's business,
    // and a link blog's notes are short, so it counts entries that link
    // elsewhere and finds no stubs among notes.
    let typical = if crawl {
        0
    } else {
        let stored = db::get_recent_item_contents(pool, feed.id, TYPICAL_ENTRIES).await?;
        let fresh = parsed.entries.iter().filter_map(|entry| {
            Some((entry.links.first()?.href.as_str(), entry_content(entry)))
        });
        let counts = stored
            .iter()
            .map(|(url, content)| (url.as_str(), content.as_str()))
            .chain(fresh)
            .filter(|(url, _)| !url.is_empty() && !extract::same_site(url, site))
            .map(|(_, content)| extract::word_count(content))
            .collect();
        extract::typical_words(counts)
    };
    let is_stub = |url: &str, content: &str| {
        !crawl
            && !url.is_empty()
            && !extract::same_site(url, site)
            && extract::is_stub(extract::word_count(content), typical)
    };

    for entry in parsed.entries {
        let guid = entry.id;
        let entry_title = entry.title.map(|t| t.content).unwrap_or_default();
        let author = entry
            .authors
            .first()
            .map(|a| a.name.clone())
            .unwrap_or_default();
        let url = entry
            .links
            .first()
            .map(|l| l.href.clone())
            .unwrap_or_default();
        let content = entry
            .content
            .and_then(|c| c.body)
            .or_else(|| entry.summary.map(|s| s.content))
            .unwrap_or_default();
        let published_at = entry.published.or(entry.updated).map(|dt| dt.timestamp());
        let mut image_url = entry_image(&entry.media)
            .and_then(|image| resolve_url(&feed.url, &image))
            .unwrap_or_default();

        // only crawl entries we have not stored yet: one page load per
        // article, not one per fetch cycle.
        let wants_page = crawl || is_stub(&url, &content);
        let is_new = wants_page && !url.is_empty() && !db::item_exists(pool, &guid).await?;
        let mut fetched = None;
        let content = if is_new {
            let page = match pages.remove(&url) {
                Some(page) => Ok(page),
                None => crawler.fetch(&url).await,
            };
            fetched = Some(page.is_ok());
            match page {
                // a stub keeps its words unless the page has the article.
                Ok(page) if crawl || extract::is_summary_of(&content, &page.content) => {
                    // the extracted article often lacks the lead picture
                    // the feed's own content had; the page names it.
                    if image_url.is_empty() {
                        image_url = page.image.unwrap_or_default();
                    }
                    page.content
                }
                Ok(_) => content,
                Err(e) => {
                    warn!(feed_id = feed.id, %url, "content fetch failed: {e:#}");
                    content
                }
            }
        } else {
            content
        };

        db::insert_item(
            pool,
            feed.id,
            &guid,
            &entry_title,
            &author,
            &url,
            &content,
            &image_url,
            published_at,
        )
        .await?;
        if let Some(fetched) = fetched {
            db::set_guid_crawled(pool, &guid, fetched).await?;
        }
    }

    if crawl {
        backfill(pool, crawler, feed.id, pages).await?;
    } else if typical > 0 {
        backfill_stubs(pool, crawler, feed.id, |url, content| is_stub(url, content)).await?;
    }

    info!(feed_id = feed.id, "done");
    Ok(())
}

/// Give entries stored before their feed started crawling their pages, a
/// few per fetch. `pages` are ones already downloaded in this fetch.
async fn backfill(
    pool: &SqlitePool,
    crawler: &extract::Crawler,
    feed_id: i64,
    mut pages: HashMap<String, extract::Page>,
) -> Result<()> {
    for item in db::get_uncrawled_items(pool, feed_id, BACKFILL_PER_FETCH).await? {
        let page = match pages.remove(&item.url) {
            Some(page) => Ok(page),
            None => crawler.fetch(&item.url).await,
        };
        match page {
            Ok(page) => {
                // keep what is stored when the page offers no more, e.g. an
                // entry that was crawled before this was tracked.
                if extract::word_count(&page.content) > extract::word_count(&item.content) {
                    db::update_entry_content(pool, item.id, &page.content).await?;
                }
                if let Some(image) = &page.image {
                    db::set_entry_image_if_missing(pool, item.id, image).await?;
                }
                db::set_item_crawled(pool, item.id, true).await?;
            }
            Err(e) => {
                warn!(feed_id, url = %item.url, "content fetch failed: {e:#}");
                db::set_item_crawled(pool, item.id, false).await?;
            }
        }
    }
    Ok(())
}

/// Give a feed's stored stubs their page, a few per fetch.
async fn backfill_stubs(
    pool: &SqlitePool,
    crawler: &extract::Crawler,
    feed_id: i64,
    is_stub: impl Fn(&str, &str) -> bool,
) -> Result<()> {
    // the shortest entries are the stubs; the rest are left as they are,
    // to be crawled should the feed start crawling.
    for item in db::get_shortest_uncrawled_items(pool, feed_id, BACKFILL_PER_FETCH).await? {
        if !is_stub(&item.url, &item.content) {
            continue;
        }
        match crawler.fetch(&item.url).await {
            Ok(page) => {
                if extract::is_summary_of(&item.content, &page.content) {
                    db::update_entry_content(pool, item.id, &page.content).await?;
                    if let Some(image) = &page.image {
                        db::set_entry_image_if_missing(pool, item.id, image).await?;
                    }
                }
                db::set_item_crawled(pool, item.id, true).await?;
            }
            Err(e) => {
                warn!(feed_id, url = %item.url, "content fetch failed: {e:#}");
                db::set_item_crawled(pool, item.id, false).await?;
            }
        }
    }
    Ok(())
}

async fn fetch_favicon(client: &reqwest::Client, url: &str) -> Result<String> {
    let response = client.get(url).send().await?;
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/x-icon")
        .to_string();
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("image/x-icon")
        .trim();
    let bytes = response.bytes().await?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(format!("{mime};base64,{encoded}"))
}

#[cfg(test)]
mod tests {
    use super::entry_image;

    fn image_of(item: &str) -> Option<String> {
        let feed = format!(
            r#"<?xml version="1.0"?><rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
            <channel><title>t</title><link>https://example.com</link><description>d</description>
            <item><title>a</title><guid>1</guid>{item}</item></channel></rss>"#
        );
        let parsed = feed_rs::parser::parse(feed.as_bytes()).unwrap();
        entry_image(&parsed.entries[0].media)
    }

    #[test]
    fn takes_the_media_thumbnail() {
        let image = image_of(r#"<media:thumbnail url="https://example.com/t.jpg"/>"#);
        assert_eq!(image.as_deref(), Some("https://example.com/t.jpg"));
    }

    #[test]
    fn takes_an_image_enclosure_or_media_content() {
        let image = image_of(r#"<enclosure url="https://example.com/e.png" type="image/png" length="1"/>"#);
        assert_eq!(image.as_deref(), Some("https://example.com/e.png"));
        let image = image_of(r#"<media:content url="https://example.com/c.webp" medium="image"/>"#);
        assert_eq!(image.as_deref(), Some("https://example.com/c.webp"));
    }

    #[test]
    fn ignores_audio_and_entries_without_media() {
        assert_eq!(image_of(r#"<enclosure url="https://example.com/e.mp3" type="audio/mpeg" length="1"/>"#), None);
        assert_eq!(image_of(""), None);
    }
}

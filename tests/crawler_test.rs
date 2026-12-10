//! The fetcher's own decision on whether a feed needs its entries' pages
//! fetched, and the catching up of entries stored before it did.

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::str::FromStr;

const SENTENCE: &str = "The second law of thermodynamics says that entropy only ever \
    grows, and a long enough wait turns every structure into a thin, even haze of \
    particles with nothing left to do.";

async fn setup_test_db() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:").unwrap().create_if_missing(true);
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await.unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    sqlx::query("INSERT INTO groups (id, name) VALUES (1, 'Tech')").execute(&pool).await.unwrap();
    pool
}

fn rss(base: &str, description: &str) -> String {
    let items: String = (1..=4)
        .map(|n| {
            format!(
                "<item><title>Post {n}</title><guid>post-{n}</guid><link>{base}/post/{n}</link>\
                 <description><![CDATA[{description}]]></description></item>"
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>Site</title>\
         <link>{base}</link><description>d</description>{items}</channel></rss>"
    )
}

/// A site with a feed of teasers at /summaries, a feed of whole articles at
/// /full, and the articles themselves at /post/{n}. Returns its address.
async fn serve_site() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let article = format!("<p>{SENTENCE}</p>").repeat(8);
    let page = format!(
        "<html><head><title>Post</title></head><body><nav><a href=\"/\">Home</a></nav>\
         <article><h1>Post</h1>{article}</article><footer>Subscribe</footer></body></html>"
    );
    let summaries = rss(&base, "<p>A short teaser. Read more</p>");
    let full = rss(&base, &article);
    let app = axum::Router::new()
        .route("/summaries", axum::routing::get(move || { let body = summaries.clone(); async move { body } }))
        .route("/full", axum::routing::get(move || { let body = full.clone(); async move { body } }))
        .route(
            "/post/{n}",
            axum::routing::get(move || { let page = page.clone(); async move { axum::response::Html(page) } }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn crawler() -> slurp::extract::Crawler {
    slurp::extract::Crawler::new(None).unwrap()
}

async fn add_feed(pool: &SqlitePool, url: &str, crawler: bool, decided: bool) {
    sqlx::query("INSERT INTO feeds (id, url, group_id, crawler, crawler_decided) VALUES (1, ?, 1, ?, ?)")
        .bind(url)
        .bind(crawler)
        .bind(decided)
        .execute(pool)
        .await
        .unwrap();
}

async fn feed_setting(pool: &SqlitePool) -> (bool, bool) {
    sqlx::query_as("SELECT crawler, crawler_decided FROM feeds WHERE id = 1").fetch_one(pool).await.unwrap()
}

/// Content and crawled state of the entry with this guid.
async fn item(pool: &SqlitePool, guid: &str) -> (String, i64) {
    sqlx::query_as("SELECT content, crawled FROM items WHERE guid = ?").bind(guid).fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn a_feed_of_summaries_starts_crawling() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    add_feed(&pool, &format!("{base}/summaries"), false, false).await;

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    assert_eq!(feed_setting(&pool).await, (true, true));
    for guid in ["post-1", "post-4"] {
        let (content, crawled) = item(&pool, guid).await;
        assert!(content.contains("second law of thermodynamics"), "{guid}: {content}");
        assert_eq!(crawled, 1);
    }
}

#[tokio::test]
async fn a_feed_of_whole_articles_is_left_alone() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    add_feed(&pool, &format!("{base}/full"), false, false).await;

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    assert_eq!(feed_setting(&pool).await, (false, true));
    assert_eq!(item(&pool, "post-1").await.1, 0);
}

#[tokio::test]
async fn a_setting_made_by_hand_is_kept() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    add_feed(&pool, &format!("{base}/summaries"), false, true).await;

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    assert_eq!(feed_setting(&pool).await, (false, true));
    assert!(item(&pool, "post-1").await.0.contains("A short teaser"));
}

#[tokio::test]
async fn setting_the_crawler_through_the_api_settles_it() {
    let pool = setup_test_db().await;
    add_feed(&pool, "http://example.com/feed", true, false).await;
    slurp::db::update_feed(&pool, 1, None, None, None, None, Some(false)).await.unwrap();
    assert_eq!(feed_setting(&pool).await, (false, true));

    let id = slurp::db::create_feed(&pool, "http://example.com/other", 1, false).await.unwrap();
    let decided: (bool,) =
        sqlx::query_as("SELECT crawler_decided FROM feeds WHERE id = ?").bind(id).fetch_one(&pool).await.unwrap();
    assert!(!decided.0);
}

#[tokio::test]
async fn a_feed_that_links_elsewhere_is_left_alone() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    // the same teasers, but the feed says its site is somewhere else.
    let feed = rss(&base, "<p>A short teaser. Read more</p>").replace(
        &format!("<link>{base}</link>"),
        "<link>https://aggregator.example</link>",
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://localhost:{}/feed", listener.local_addr().unwrap().port());
    let app = axum::Router::new()
        .route("/feed", axum::routing::get(move || { let body = feed.clone(); async move { body } }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    add_feed(&pool, &url, false, false).await;

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    assert_eq!(feed_setting(&pool).await, (false, true));
}

#[tokio::test]
async fn a_reading_lists_stubs_get_their_page() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    // a feed elsewhere that carries the whole of the articles it links to,
    // save one it could not get.
    let whole = format!("<p>{SENTENCE}</p>").repeat(16);
    let stub = "<p>Someone | Site | 9th December | U</p><p>Read the full article on the site...</p>";
    let feed = rss(&base, &whole)
        .replace(&format!("<link>{base}</link>"), "<link>https://reading.example</link>")
        .replacen(&whole, stub, 1);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://localhost:{}/feed", listener.local_addr().unwrap().port());
    let app = axum::Router::new()
        .route("/feed", axum::routing::get(move || { let body = feed.clone(); async move { body } }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    add_feed(&pool, &url, false, true).await;
    // stored on earlier fetches: a stub whose page is there, and one whose
    // page is gone.
    for (guid, path) in [("old", "post/9"), ("gone", "missing")] {
        slurp::db::insert_item(&pool, 1, guid, "Old", "", &format!("{base}/{path}"), stub, "", Some(1))
            .await
            .unwrap();
    }

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    let (content, crawled) = item(&pool, "post-1").await;
    assert!(content.contains("second law of thermodynamics"), "{content}");
    assert_eq!(crawled, 1);
    // the feed's own articles are kept as it sent them.
    assert_eq!(item(&pool, "post-2").await, (whole.clone(), 0));
    let (content, crawled) = item(&pool, "old").await;
    assert!(content.contains("second law of thermodynamics"), "{content}");
    assert_eq!(crawled, 1);
    assert_eq!(item(&pool, "gone").await, (stub.to_string(), 2));
}

#[tokio::test]
async fn a_link_blogs_notes_are_not_stubs() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    let feed = rss(&base, "<p>A short note on this.</p>")
        .replace(&format!("<link>{base}</link>"), "<link>https://notes.example</link>");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://localhost:{}/feed", listener.local_addr().unwrap().port());
    let app = axum::Router::new()
        .route("/feed", axum::routing::get(move || { let body = feed.clone(); async move { body } }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    add_feed(&pool, &url, false, true).await;

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    assert_eq!(item(&pool, "post-1").await, ("<p>A short note on this.</p>".to_string(), 0));
}

#[tokio::test]
async fn stored_entries_catch_up_once_their_feed_crawls() {
    let pool = setup_test_db().await;
    let base = serve_site().await;
    add_feed(&pool, &format!("{base}/summaries"), false, false).await;
    // stored on earlier fetches: one the feed no longer lists, one whose
    // page is gone.
    for (guid, path) in [("old", "post/9"), ("gone", "missing")] {
        slurp::db::insert_item(&pool, 1, guid, "Old", "", &format!("{base}/{path}"), "A short teaser.", "", Some(1))
            .await
            .unwrap();
    }

    slurp::fetcher::fetch_single(&pool, &crawler(), 1).await.unwrap();

    let (content, crawled) = item(&pool, "old").await;
    assert!(content.contains("second law of thermodynamics"));
    assert_eq!(crawled, 1);
    assert_eq!(item(&pool, "gone").await, ("A short teaser.".to_string(), 2));
}

/// A site whose pages refuse slurp (/walled), have no article or only a
/// line of one until their scripts run (/script, /frame), or are missing
/// (/missing), and a FlareSolverr
/// stand-in at /v1 that answers with the article, or fails for /stuck.
/// Returns the site's address and how many times the solver was asked.
async fn serve_walled_site() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let counter = asked.clone();
    let page = format!(
        "<html><head><title>Post</title></head><body><article><h1>Post</h1>{}</article></body></html>",
        format!("<p>{SENTENCE}</p>").repeat(8)
    );
    let solve = move |axum::Json(request): axum::Json<serde_json::Value>| {
        let page = page.clone();
        counter.fetch_add(1, Ordering::SeqCst);
        async move {
            assert_eq!(request["cmd"], "request.get");
            let url = request["url"].as_str().unwrap().to_string();
            axum::Json(if url.ends_with("/stuck") {
                serde_json::json!({"status": "error", "message": "Challenge not solved"})
            } else {
                serde_json::json!({"status": "ok", "message": "",
                    "solution": {"url": url, "status": 200, "response": page}})
            })
        }
    };
    let app = axum::Router::new()
        .route("/v1", axum::routing::post(solve))
        .route("/walled", axum::routing::get(|| async { axum::http::StatusCode::FORBIDDEN }))
        .route("/stuck", axum::routing::get(|| async { axum::http::StatusCode::SERVICE_UNAVAILABLE }))
        .route(
            "/frame",
            axum::routing::get(|| async {
                axum::response::Html(format!("<html><body><article><h1>Post</h1><p>{SENTENCE}</p></article></body></html>"))
            }),
        )
        .route(
            "/script",
            axum::routing::get(|| async { axum::response::Html("<html><body><div id=\"app\"></div></body></html>") }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, asked)
}

#[tokio::test]
async fn pages_that_refuse_slurp_come_through_the_solver() {
    use std::sync::atomic::Ordering;
    let (base, asked) = serve_walled_site().await;
    let plain = crawler();
    let solving = slurp::extract::Crawler::new(Some(&format!("{base}/v1"))).unwrap();

    assert!(plain.fetch(&format!("{base}/walled")).await.is_err());
    assert!(plain.fetch(&format!("{base}/script")).await.is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    let frame = plain.fetch(&format!("{base}/frame")).await.unwrap();
    assert!(slurp::extract::word_count(&frame.content) < 50);
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    for path in ["walled", "script", "frame"] {
        let page = solving.fetch(&format!("{base}/{path}")).await.unwrap();
        assert!(slurp::extract::word_count(&page.content) > 150, "{path}");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 3);

    // a missing page is not the solver's business.
    assert!(solving.fetch(&format!("{base}/missing")).await.is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 3);

    // when the solver fails too, both reasons are told.
    let error = format!("{:#}", solving.fetch(&format!("{base}/stuck")).await.unwrap_err());
    assert!(error.contains("503") && error.contains("Challenge not solved"), "{error}");
}

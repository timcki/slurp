use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;
use tower::ServiceExt;

async fn setup_test_db() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .create_if_missing(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();

    // Run all migrations
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .unwrap();

    pool
}

async fn insert_test_data(pool: &SqlitePool) {
    sqlx::query("INSERT INTO groups (id, name) VALUES (1, 'Tech')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO groups (id, name) VALUES (2, 'News')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO feeds (id, url, title, site_url, group_id) VALUES (1, 'http://example.com/feed', 'Example Feed', 'http://example.com', 1)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO feeds (id, url, title, site_url, group_id) VALUES (2, 'http://news.com/rss', 'News Feed', 'http://news.com', 2)")
        .execute(pool)
        .await
        .unwrap();

    // Insert items
    sqlx::query("INSERT INTO items (id, feed_id, guid, title, author, url, content, published_at, is_read, is_starred) VALUES (1, 1, 'guid1', 'Article One', 'Alice', 'http://example.com/1', 'Content one', 1000, 0, 0)")
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO items (id, feed_id, guid, title, author, url, content, published_at, is_read, is_starred) VALUES (2, 1, 'guid2', 'Article Two', 'Bob', 'http://example.com/2', 'Content two', 2000, 1, 0)")
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO items (id, feed_id, guid, title, author, url, content, published_at, is_read, is_starred) VALUES (3, 2, 'guid3', 'News One', 'Charlie', 'http://news.com/1', 'News content', 3000, 0, 1)")
        .execute(pool).await.unwrap();
}

fn make_app(pool: SqlitePool) -> axum::Router {
    let state = slurp::server::AppState {
        pool,
        api_key: "test-token".to_string(),
        refresh_trigger: None,
        crawler: slurp::extract::Crawler::new(None).unwrap(),
    };
    slurp::server::router(state)
}

fn auth_header() -> (&'static str, &'static str) {
    ("X-Auth-Token", "test-token")
}

async fn get_json(app: &axum::Router, path: &str) -> (StatusCode, Value) {
    let (hk, hv) = auth_header();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header(hk, hv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

async fn request_with_body(
    app: &axum::Router,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let (hk, hv) = auth_header();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(hk, hv)
                .header("Content-Type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

async fn put_no_body(app: &axum::Router, path: &str) -> StatusCode {
    let (hk, hv) = auth_header();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(path)
                .header(hk, hv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    response.status()
}

// ---------------------------------------------------------------------------
// Auth tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_auth_x_auth_token() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/me").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["username"], "admin");
}

#[tokio::test]
async fn test_auth_basic() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let encoded = base64::engine::general_purpose::STANDARD.encode("user:test-token");
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/me")
                .header("Authorization", format!("Basic {encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_auth_rejected() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/me")
                .header("X-Auth-Token", "wrong-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_auth_missing() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/me")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------------
// Health endpoints (unauthenticated)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_healthcheck() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthcheck")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_healthz() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

// ---------------------------------------------------------------------------
// Categories
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_get_categories() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/categories").await;
    assert_eq!(status, StatusCode::OK);
    let cats = json.as_array().unwrap();
    assert_eq!(cats.len(), 2);
}

#[tokio::test]
async fn test_get_categories_with_counts() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/categories?counts=true").await;
    assert_eq!(status, StatusCode::OK);
    let cats = json.as_array().unwrap();
    // Tech has 2 feeds items (1 unread), News has 1 (1 unread)
    let tech = cats.iter().find(|c| c["title"] == "Tech").unwrap();
    assert_eq!(tech["feed_count"], 1);
    assert_eq!(tech["total_unread"], 1);
}

#[tokio::test]
async fn test_create_category() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let (status, json) = request_with_body(
        &app,
        "POST",
        "/v1/categories",
        json!({"title": "Science"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(json["title"], "Science");
    assert!(json["id"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn test_update_category() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = request_with_body(
        &app,
        "PUT",
        "/v1/categories/1",
        json!({"title": "Technology"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["title"], "Technology");
}

#[tokio::test]
async fn test_delete_category() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let status = {
        let (hk, hv) = auth_header();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/v1/categories/2")
                    .header(hk, hv)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        response.status()
    };
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Verify it's gone
    let (status, json) = get_json(&app, "/v1/categories").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json.as_array().unwrap().len(), 1);
}

// ---------------------------------------------------------------------------
// Feeds
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_get_feeds() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/feeds").await;
    assert_eq!(status, StatusCode::OK);
    let feeds = json.as_array().unwrap();
    assert_eq!(feeds.len(), 2);
    // Verify category is nested
    assert!(feeds[0]["category"]["id"].as_i64().is_some());
}

#[tokio::test]
async fn test_get_feed() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/feeds/1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["title"], "Example Feed");
    assert_eq!(json["category"]["title"], "Tech");
}

#[tokio::test]
async fn test_get_feed_not_found() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let (status, _) = get_json(&app, "/v1/feeds/999").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_create_feed() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = request_with_body(
        &app,
        "POST",
        "/v1/feeds",
        json!({"feed_url": "http://new.com/rss", "category_id": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(json["feed_url"], "http://new.com/rss");
}

#[tokio::test]
async fn test_delete_feed() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (hk, hv) = auth_header();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/v1/feeds/1")
                .header(hk, hv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn test_feed_counters() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/feeds/counters").await;
    assert_eq!(status, StatusCode::OK);
    // Feed 1: 1 read, 1 unread; Feed 2: 0 read, 1 unread
    assert_eq!(json["reads"]["1"], 1);
    assert_eq!(json["unreads"]["1"], 1);
    assert_eq!(json["reads"]["2"], 0);
    assert_eq!(json["unreads"]["2"], 1);
}

// ---------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_get_entries() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/entries").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 3);
    assert_eq!(json["entries"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn test_get_entries_filter_unread() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/entries?status=unread").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 2);
}

#[tokio::test]
async fn test_get_entries_filter_starred() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/entries?starred=true").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 1);
    assert_eq!(json["entries"][0]["starred"], true);
}

#[tokio::test]
async fn test_get_entry() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["title"], "Article One");
    assert_eq!(json["status"], "unread");
    assert_eq!(json["feed"]["title"], "Example Feed");
}

#[tokio::test]
async fn test_update_entries_status() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, _) = request_with_body(
        &app,
        "PUT",
        "/v1/entries",
        json!({"entry_ids": [1, 3], "status": "read"}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Verify
    let (_, json) = get_json(&app, "/v1/entries?status=unread").await;
    assert_eq!(json["total"], 0);
}

#[tokio::test]
async fn test_toggle_bookmark() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    // Entry 1 is not starred
    let status = put_no_body(&app, "/v1/entries/1/bookmark").await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Verify it's now starred
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["starred"], true);

    // Toggle back
    let status = put_no_body(&app, "/v1/entries/1/bookmark").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["starred"], false);
}

// ---------------------------------------------------------------------------
// Mark all as read
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_mark_feed_entries_as_read() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let status = put_no_body(&app, "/v1/feeds/1/mark-all-as-read").await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, json) = get_json(&app, "/v1/feeds/1/entries?status=unread").await;
    assert_eq!(json["total"], 0);
}

#[tokio::test]
async fn test_mark_category_entries_as_read() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let status = put_no_body(&app, "/v1/categories/1/mark-all-as-read").await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, json) = get_json(&app, "/v1/categories/1/entries?status=unread").await;
    assert_eq!(json["total"], 0);
}

// ---------------------------------------------------------------------------
// Version
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_version() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/version").await;
    assert_eq!(status, StatusCode::OK);
    assert!(json["version"].as_str().is_some());
}

// ---------------------------------------------------------------------------
// OPML export
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_export_opml() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (hk, hv) = auth_header();
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/export")
                .header(hk, hv)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("<opml"));
    assert!(text.contains("Example Feed"));
}

// ---------------------------------------------------------------------------
// Category entries/feeds
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_get_category_entries() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/categories/1/entries").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 2); // Feed 1 has 2 items, belongs to category 1
}

#[tokio::test]
async fn test_get_category_feeds() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/categories/1/feeds").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json.as_array().unwrap().len(), 1);
}

// ---------------------------------------------------------------------------
// Feed entries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_get_feed_entries() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/feeds/1/entries").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 2);
}

// ---------------------------------------------------------------------------
// Regression: incremental sync (?after=) must see newly fetched entries.
//
// insert_item used to omit changed_at, so every fetched entry landed at the
// column default of 0. get_entries_filtered turns `?after=` into
// `changed_at > ?`, so clients doing delta sync received an empty set forever
// while the server happily returned 200. Clients that re-fetch everything
// (e.g. ReadKit) never noticed; clients that sync deltas silently stopped
// showing new articles.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_insert_item_sets_changed_at() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    slurp::db::insert_item(
        &pool,
        1,
        "guid-new",
        "Fresh Article",
        "Dana",
        "http://example.com/new",
        "Fresh content",
        "",
        Some(4000),
    )
    .await
    .unwrap();

    let changed_at: (i64,) = sqlx::query_as("SELECT changed_at FROM items WHERE guid = 'guid-new'")
        .fetch_one(&pool)
        .await
        .unwrap();

    assert!(
        changed_at.0 > 0,
        "insert_item must stamp changed_at; got {} (entry would be invisible to ?after= sync)",
        changed_at.0
    );
}

#[tokio::test]
async fn test_incremental_sync_returns_new_entries() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    let before: (i64,) = sqlx::query_as("SELECT unixepoch() - 1")
        .fetch_one(&pool)
        .await
        .unwrap();

    slurp::db::insert_item(
        &pool,
        1,
        "guid-new",
        "Fresh Article",
        "Dana",
        "http://example.com/new",
        "Fresh content",
        "",
        Some(4000),
    )
    .await
    .unwrap();

    let app = make_app(pool);
    let (status, json) = get_json(&app, &format!("/v1/entries?after={}", before.0)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json["total"], 1,
        "a delta sync since just before the insert must return the new entry"
    );
    assert_eq!(json["entries"][0]["title"], "Fresh Article");
}

// ---------------------------------------------------------------------------
// Regression: response shapes must match the Miniflux contract.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_never_fetched_feed_has_parseable_checked_at() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);

    let (status, json) = get_json(&app, "/v1/feeds").await;
    assert_eq!(status, StatusCode::OK);

    for feed in json.as_array().unwrap() {
        let checked_at = feed["checked_at"].as_str().unwrap();
        assert!(
            !checked_at.is_empty(),
            "checked_at must never be an empty string: strict date decoders throw, \
             and one bad element aborts the whole array decode"
        );
        assert!(
            chrono::DateTime::parse_from_rfc3339(checked_at).is_ok(),
            "checked_at must be RFC3339, got {checked_at:?}"
        );
        assert!(
            feed.get("icon").is_some(),
            "icon must always be present (null when absent), never an omitted key"
        );
    }
}

#[tokio::test]
async fn test_nested_entry_feed_matches_top_level_feed_shape() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);

    let (_, feeds) = get_json(&app, "/v1/feeds").await;
    let (_, entries) = get_json(&app, "/v1/entries").await;

    let mut top_level: Vec<&String> = feeds[0].as_object().unwrap().keys().collect();
    let mut nested: Vec<&String> = entries["entries"][0]["feed"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    top_level.sort();
    nested.sort();

    assert_eq!(
        top_level, nested,
        "the feed object nested in an entry must have the same keys as a \
         top-level /v1/feeds object: clients decode both with one model"
    );
}

#[tokio::test]
async fn test_entry_has_miniflux_optional_collections() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);

    let (status, json) = get_json(&app, "/v1/entries").await;
    assert_eq!(status, StatusCode::OK);

    let entry = &json["entries"][0];
    assert!(
        entry["enclosures"].is_array(),
        "enclosures must be an array, never absent or null"
    );
    assert!(
        entry["tags"].is_array(),
        "tags must be an array, never absent or null"
    );
    assert!(entry["comments_url"].is_string());
    assert!(entry["share_code"].is_string());
}

#[tokio::test]
async fn test_version_is_miniflux_compatible() {
    let pool = setup_test_db().await;
    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/version").await;

    assert_eq!(status, StatusCode::OK);
    let version = json["version"].as_str().unwrap();
    assert!(
        version.starts_with("2."),
        "clients gate features on a Miniflux 2.x version string, got {version:?}"
    );
    for key in ["commit", "build_date", "go_version", "compiler", "arch", "os"] {
        assert!(json.get(key).is_some(), "/v1/version must include {key}");
    }
}

// --- Full content ---

/// Serve one article page on a local port and return its URL.
async fn serve_article() -> String {
    let paragraph = "<p>The second law of thermodynamics says that entropy \
        only ever grows, and a long enough wait turns every structure into a \
        thin, even haze of particles with nothing left to do.</p>";
    let page = format!(
        "<html><head><title>Brains</title></head><body>\
         <nav><a href=\"/\">Home</a></nav>\
         <article><h1>Brains</h1>{}</article>\
         <footer>Subscribe to our newsletter</footer></body></html>",
        paragraph.repeat(8)
    );
    let app = axum::Router::new().route(
        "/post",
        axum::routing::get(move || {
            let page = page.clone();
            async move { axum::response::Html(page) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/post")
}

#[tokio::test]
async fn test_feed_crawler_defaults_off_and_can_be_set() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let app = make_app(pool);

    let (_, json) = get_json(&app, "/v1/feeds/1").await;
    assert_eq!(json["crawler"], false);

    let (status, json) =
        request_with_body(&app, "PUT", "/v1/feeds/1", json!({"crawler": true})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["crawler"], true);

    // the feed nested in an entry reports it too, and other feeds are untouched.
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["feed"]["crawler"], true);
    let (_, json) = get_json(&app, "/v1/feeds/2").await;
    assert_eq!(json["crawler"], false);

    let (status, json) = request_with_body(
        &app,
        "POST",
        "/v1/feeds",
        json!({"feed_url": "http://full.com/rss", "category_id": 1, "crawler": true}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(json["crawler"], true);
}

#[tokio::test]
async fn test_fetch_content_returns_the_article() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let url = serve_article().await;
    sqlx::query("UPDATE items SET url = ? WHERE id = 1")
        .bind(&url)
        .execute(&pool)
        .await
        .unwrap();
    let app = make_app(pool);

    let (status, json) = get_json(&app, "/v1/entries/1/fetch-content").await;
    assert_eq!(status, StatusCode::OK);
    let content = json["content"].as_str().unwrap();
    assert!(content.contains("second law of thermodynamics"));
    assert!(!content.contains("Subscribe to our newsletter"));
    assert_eq!(json["reading_time"], 2);

    // without update_content the stored entry keeps the feed's text.
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["content"], "Content one");

    let (status, _) = get_json(&app, "/v1/entries/1/fetch-content?update_content=true").await;
    assert_eq!(status, StatusCode::OK);
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert!(json["content"].as_str().unwrap().contains("second law of thermodynamics"));
    assert_eq!(json["reading_time"], 2);
}

#[tokio::test]
async fn test_fetch_content_errors() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    // nothing listens on port 9, so the page cannot be fetched.
    sqlx::query("UPDATE items SET url = 'http://127.0.0.1:9/post' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = make_app(pool);

    let (status, _) = get_json(&app, "/v1/entries/999/fetch-content").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, json) =
        get_json(&app, "/v1/entries/1/fetch-content?update_content=true").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(json["error_message"].as_str().unwrap().contains("original content"));
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["content"], "Content one");
}

#[tokio::test]
async fn test_entry_picture_is_an_image_enclosure_and_is_backfilled() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    // an entry stored without a picture gets one when a later fetch has it.
    slurp::db::insert_item(&pool, 1, "guid1", "Article One", "Alice", "http://example.com/1", "x", "http://example.com/a.png?w=2", Some(1000))
        .await
        .unwrap();

    let app = make_app(pool);
    let (status, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["content"], "Content one");
    assert_eq!(json["enclosures"][0]["url"], "http://example.com/a.png?w=2");
    assert_eq!(json["enclosures"][0]["mime_type"], "image/png");

    let (_, json) = get_json(&app, "/v1/entries/2").await;
    assert_eq!(json["enclosures"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn test_entry_is_unreadable_once_its_page_failed() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;
    let long = "<p>word </p>".repeat(120);
    sqlx::query("UPDATE items SET content = ?, changed_at = 5 WHERE id = 3").bind(&long).execute(&pool).await.unwrap();
    sqlx::query("UPDATE items SET changed_at = 5 WHERE id = 1").execute(&pool).await.unwrap();
    let app = make_app(pool.clone());

    // not tried yet: the page may still bring the article.
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["unreadable"], false);

    slurp::db::set_item_crawled(&pool, 1, false).await.unwrap();
    slurp::db::set_item_crawled(&pool, 3, false).await.unwrap();
    let (_, json) = get_json(&app, "/v1/entries/1").await;
    assert_eq!(json["unreadable"], true);
    // the feed's own text is there to read.
    let (_, json) = get_json(&app, "/v1/entries/3").await;
    assert_eq!(json["unreadable"], false);

    // a client syncing what changed hears of it.
    let (_, json) = get_json(&app, "/v1/entries?after=10").await;
    let ids: Vec<i64> = json["entries"].as_array().unwrap().iter().map(|e| e["id"].as_i64().unwrap()).collect();
    assert!(ids.contains(&1), "{ids:?}");
}

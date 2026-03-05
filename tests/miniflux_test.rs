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

//! Integration tests for Fever API mark operations

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

async fn setup_test_db() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .create_if_missing(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();

    // Create schema
    sqlx::query(
        r#"
        CREATE TABLE groups (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE
        );
        CREATE TABLE feeds (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            url TEXT NOT NULL UNIQUE,
            title TEXT NOT NULL DEFAULT '',
            group_id INTEGER NOT NULL REFERENCES groups(id)
        );
        CREATE TABLE items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            feed_id INTEGER NOT NULL REFERENCES feeds(id),
            guid TEXT NOT NULL UNIQUE,
            title TEXT NOT NULL DEFAULT '',
            author TEXT NOT NULL DEFAULT '',
            url TEXT NOT NULL DEFAULT '',
            content TEXT NOT NULL DEFAULT '',
            published_at INTEGER,
            created_at INTEGER NOT NULL DEFAULT (unixepoch()),
            is_read INTEGER NOT NULL DEFAULT 0
        );
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    pool
}

async fn insert_test_data(pool: &SqlitePool) {
    // Create group
    sqlx::query("INSERT INTO groups (id, name) VALUES (1, 'Tech')")
        .execute(pool)
        .await
        .unwrap();

    // Create feed
    sqlx::query("INSERT INTO feeds (id, url, title, group_id) VALUES (1, 'http://example.com/feed', 'Example', 1)")
        .execute(pool)
        .await
        .unwrap();

    // Create items with different timestamps
    // Item 1: published at timestamp 1000 (old)
    // Item 2: published at timestamp 2000 (middle)
    // Item 3: published at timestamp 3000 (new)
    sqlx::query("INSERT INTO items (id, feed_id, guid, title, published_at, is_read) VALUES (1, 1, 'guid1', 'Old Article', 1000, 0)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO items (id, feed_id, guid, title, published_at, is_read) VALUES (2, 1, 'guid2', 'Middle Article', 2000, 0)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO items (id, feed_id, guid, title, published_at, is_read) VALUES (3, 1, 'guid3', 'New Article', 3000, 0)")
        .execute(pool)
        .await
        .unwrap();
}

async fn get_unread_count(pool: &SqlitePool) -> i64 {
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM items WHERE is_read = 0")
        .fetch_one(pool)
        .await
        .unwrap();
    count
}

async fn get_unread_ids(pool: &SqlitePool) -> Vec<i64> {
    let rows: Vec<(i64,)> = sqlx::query_as("SELECT id FROM items WHERE is_read = 0 ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap();
    rows.into_iter().map(|(id,)| id).collect()
}

// Inline the fixed mark_feed_read function for testing
async fn mark_feed_read(pool: &SqlitePool, feed_id: i64, before: Option<i64>) {
    if let Some(ts) = before {
        sqlx::query(
            "UPDATE items SET is_read = 1 WHERE feed_id = ? AND COALESCE(published_at, created_at) < ?",
        )
        .bind(feed_id)
        .bind(ts)
        .execute(pool)
        .await
        .unwrap();
    } else {
        sqlx::query("UPDATE items SET is_read = 1 WHERE feed_id = ?")
            .bind(feed_id)
            .execute(pool)
            .await
            .unwrap();
    }
}

async fn mark_group_read(pool: &SqlitePool, group_id: i64, before: Option<i64>) {
    if let Some(ts) = before {
        sqlx::query(
            "UPDATE items SET is_read = 1 WHERE feed_id IN (SELECT id FROM feeds WHERE group_id = ?) \
             AND COALESCE(published_at, created_at) < ?",
        )
        .bind(group_id)
        .bind(ts)
        .execute(pool)
        .await
        .unwrap();
    } else {
        sqlx::query(
            "UPDATE items SET is_read = 1 WHERE feed_id IN (SELECT id FROM feeds WHERE group_id = ?)",
        )
        .bind(group_id)
        .execute(pool)
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn test_mark_feed_read_with_before_marks_only_older_items() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    // All 3 items should be unread
    assert_eq!(get_unread_count(&pool).await, 3);

    // Mark feed as read with before=2500
    // Should only mark items with published_at < 2500 (items 1 and 2)
    mark_feed_read(&pool, 1, Some(2500)).await;

    // Only item 3 (published_at=3000) should remain unread
    assert_eq!(get_unread_count(&pool).await, 1);
    assert_eq!(get_unread_ids(&pool).await, vec![3]);
}

#[tokio::test]
async fn test_mark_feed_read_without_before_marks_all_items() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    assert_eq!(get_unread_count(&pool).await, 3);

    // Mark feed as read without before parameter
    mark_feed_read(&pool, 1, None).await;

    // All items should be marked as read
    assert_eq!(get_unread_count(&pool).await, 0);
}

#[tokio::test]
async fn test_mark_group_read_with_before() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    assert_eq!(get_unread_count(&pool).await, 3);

    // Mark group as read with before=2500
    mark_group_read(&pool, 1, Some(2500)).await;

    // Only item 3 should remain unread
    assert_eq!(get_unread_count(&pool).await, 1);
    assert_eq!(get_unread_ids(&pool).await, vec![3]);
}

#[tokio::test]
async fn test_mark_feed_read_before_boundary() {
    let pool = setup_test_db().await;
    insert_test_data(&pool).await;

    // Mark with before=2000 (exactly at item 2's timestamp)
    // Should only mark item 1 (published_at < 2000)
    mark_feed_read(&pool, 1, Some(2000)).await;

    // Items 2 and 3 should remain unread
    assert_eq!(get_unread_count(&pool).await, 2);
    assert_eq!(get_unread_ids(&pool).await, vec![2, 3]);
}

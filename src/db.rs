use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

use crate::config::Config;

pub async fn init_pool(db_path: &str) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::from_str(&format!("sqlite:{db_path}"))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .context("connecting to database")?;

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("running migrations")?;

    Ok(pool)
}

pub async fn sync_config(pool: &SqlitePool, config: &Config) -> Result<()> {
    let config_group_names: Vec<&str> = config.groups.iter().map(|g| g.name.as_str()).collect();

    // remove groups not in config (CASCADE deletes their feeds and items)
    let existing_groups: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM groups")
        .fetch_all(pool)
        .await?;

    for (id, name) in &existing_groups {
        if !config_group_names.contains(&name.as_str()) {
            sqlx::query("DELETE FROM groups WHERE id = ?")
                .bind(id)
                .execute(pool)
                .await?;
        }
    }

    // insert missing groups
    for group in &config.groups {
        sqlx::query("INSERT OR IGNORE INTO groups (name) VALUES (?)")
            .bind(&group.name)
            .execute(pool)
            .await?;
    }

    // remove feeds not in config
    let config_feed_urls: Vec<&str> = config.feeds.iter().map(|f| f.url.as_str()).collect();

    let existing_feeds: Vec<(i64, String)> = sqlx::query_as("SELECT id, url FROM feeds")
        .fetch_all(pool)
        .await?;

    for (id, url) in &existing_feeds {
        if !config_feed_urls.contains(&url.as_str()) {
            sqlx::query("DELETE FROM feeds WHERE id = ?")
                .bind(id)
                .execute(pool)
                .await?;
        }
    }

    // insert missing feeds, updating group_id if feed already exists
    for feed in &config.feeds {
        let group_id: (i64,) = sqlx::query_as("SELECT id FROM groups WHERE name = ?")
            .bind(&feed.group)
            .fetch_one(pool)
            .await?;

        sqlx::query(
            "INSERT INTO feeds (url, group_id) VALUES (?, ?) ON CONFLICT(url) DO UPDATE SET group_id = excluded.group_id",
        )
        .bind(&feed.url)
        .bind(group_id.0)
        .execute(pool)
        .await?;
    }

    Ok(())
}

// -- Fever API query types --

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct Group {
    pub id: i64,
    #[sqlx(rename = "name")]
    pub title: String,
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct FeedGroup {
    pub group_id: i64,
    pub feed_ids: String,
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct Feed {
    pub id: i64,
    pub favicon_id: i64,
    pub title: String,
    pub url: String,
    pub site_url: String,
    #[sqlx(skip)]
    pub is_spark: i32,
    #[sqlx(rename = "last_fetched_at")]
    pub last_updated_on_time: i64,
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct Item {
    pub id: i64,
    pub feed_id: i64,
    pub title: String,
    pub author: String,
    #[sqlx(rename = "content")]
    pub html: String,
    pub url: String,
    pub is_saved: i32,
    pub is_read: i32,
    #[sqlx(rename = "ts")]
    pub created_on_time: i64,
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct Favicon {
    pub id: i64,
    pub data: String,
}

pub async fn get_groups(pool: &SqlitePool) -> Result<Vec<Group>> {
    let groups = sqlx::query_as::<_, Group>("SELECT id, name FROM groups")
        .fetch_all(pool)
        .await?;
    Ok(groups)
}

pub async fn get_feeds_groups(pool: &SqlitePool) -> Result<Vec<FeedGroup>> {
    let feed_groups = sqlx::query_as::<_, FeedGroup>(
        "SELECT group_id, GROUP_CONCAT(id) as feed_ids FROM feeds GROUP BY group_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(feed_groups)
}

pub async fn get_feeds(pool: &SqlitePool) -> Result<Vec<Feed>> {
    let feeds = sqlx::query_as::<_, Feed>(
        "SELECT id, COALESCE(favicon_id, 0) as favicon_id, title, url, site_url, \
         COALESCE(last_fetched_at, 0) as last_fetched_at FROM feeds",
    )
    .fetch_all(pool)
    .await?;
    Ok(feeds)
}

pub async fn get_items(
    pool: &SqlitePool,
    since_id: Option<i64>,
    max_id: Option<i64>,
    with_ids: Option<&[i64]>,
) -> Result<Vec<Item>> {
    let items = if let Some(ids) = with_ids {
        let placeholders: Vec<&str> = ids.iter().map(|_| "?").collect();
        let sql = format!(
            "SELECT id, feed_id, title, author, content, url, is_saved, is_read, \
             COALESCE(published_at, created_at) as ts \
             FROM items WHERE id IN ({}) ORDER BY id DESC",
            placeholders.join(",")
        );
        let mut query = sqlx::query_as::<_, Item>(&sql);
        for id in ids {
            query = query.bind(id);
        }
        query.fetch_all(pool).await?
    } else if let Some(since) = since_id {
        sqlx::query_as::<_, Item>(
            "SELECT id, feed_id, title, author, content, url, is_saved, is_read, \
             COALESCE(published_at, created_at) as ts \
             FROM items WHERE id > ? ORDER BY id ASC LIMIT 50",
        )
        .bind(since)
        .fetch_all(pool)
        .await?
    } else if let Some(max) = max_id {
        sqlx::query_as::<_, Item>(
            "SELECT id, feed_id, title, author, content, url, is_saved, is_read, \
             COALESCE(published_at, created_at) as ts \
             FROM items WHERE id < ? ORDER BY id DESC LIMIT 50",
        )
        .bind(max)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, Item>(
            "SELECT id, feed_id, title, author, content, url, is_saved, is_read, \
             COALESCE(published_at, created_at) as ts \
             FROM items ORDER BY id DESC LIMIT 50",
        )
        .fetch_all(pool)
        .await?
    };
    Ok(items)
}

pub async fn get_unread_item_ids(pool: &SqlitePool) -> Result<String> {
    let rows: Vec<(i64,)> =
        sqlx::query_as("SELECT id FROM items WHERE is_read = 0 ORDER BY id")
            .fetch_all(pool)
            .await?;
    let ids: Vec<String> = rows.iter().map(|(id,)| id.to_string()).collect();
    Ok(ids.join(","))
}

pub async fn get_saved_item_ids(pool: &SqlitePool) -> Result<String> {
    let rows: Vec<(i64,)> =
        sqlx::query_as("SELECT id FROM items WHERE is_saved = 1 ORDER BY id")
            .fetch_all(pool)
            .await?;
    let ids: Vec<String> = rows.iter().map(|(id,)| id.to_string()).collect();
    Ok(ids.join(","))
}

pub async fn get_favicons(pool: &SqlitePool) -> Result<Vec<Favicon>> {
    let favicons = sqlx::query_as::<_, Favicon>("SELECT id, data FROM favicons")
        .fetch_all(pool)
        .await?;
    Ok(favicons)
}

// -- Fetcher queries --

#[derive(sqlx::FromRow)]
pub struct FeedRow {
    pub id: i64,
    pub url: String,
    pub favicon_id: Option<i64>,
}

pub async fn get_all_feeds(pool: &SqlitePool) -> Result<Vec<FeedRow>> {
    let feeds = sqlx::query_as::<_, FeedRow>("SELECT id, url, favicon_id FROM feeds")
        .fetch_all(pool)
        .await?;
    Ok(feeds)
}

pub async fn upsert_feed_metadata(
    pool: &SqlitePool,
    feed_id: i64,
    title: &str,
    site_url: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE feeds SET title = ?, site_url = ?, last_fetched_at = unixepoch() WHERE id = ?",
    )
    .bind(title)
    .bind(site_url)
    .bind(feed_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn insert_favicon(pool: &SqlitePool, data: &str) -> Result<i64> {
    let result = sqlx::query("INSERT INTO favicons (data) VALUES (?)")
        .bind(data)
        .execute(pool)
        .await?;
    Ok(result.last_insert_rowid())
}

pub async fn set_feed_favicon(pool: &SqlitePool, feed_id: i64, favicon_id: i64) -> Result<()> {
    sqlx::query("UPDATE feeds SET favicon_id = ? WHERE id = ?")
        .bind(favicon_id)
        .bind(feed_id)
        .execute(pool)
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn insert_item(
    pool: &SqlitePool,
    feed_id: i64,
    guid: &str,
    title: &str,
    author: &str,
    url: &str,
    content: &str,
    published_at: Option<i64>,
) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO items (feed_id, guid, title, author, url, content, published_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(feed_id)
    .bind(guid)
    .bind(title)
    .bind(author)
    .bind(url)
    .bind(content)
    .bind(published_at)
    .execute(pool)
    .await?;
    Ok(())
}

// -- Read status operations --

pub async fn mark_item_read(pool: &SqlitePool, item_id: i64) -> Result<()> {
    sqlx::query("UPDATE items SET is_read = 1 WHERE id = ?")
        .bind(item_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn mark_item_unread(pool: &SqlitePool, item_id: i64) -> Result<()> {
    sqlx::query("UPDATE items SET is_read = 0 WHERE id = ?")
        .bind(item_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn mark_feed_read(pool: &SqlitePool, feed_id: i64, before: Option<i64>) -> Result<()> {
    if let Some(ts) = before {
        sqlx::query(
            "UPDATE items SET is_read = 1 WHERE feed_id = ? AND COALESCE(published_at, created_at) < ?",
        )
        .bind(feed_id)
        .bind(ts)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("UPDATE items SET is_read = 1 WHERE feed_id = ?")
            .bind(feed_id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn mark_item_saved(pool: &SqlitePool, item_id: i64) -> Result<()> {
    sqlx::query("UPDATE items SET is_saved = 1 WHERE id = ?")
        .bind(item_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn mark_item_unsaved(pool: &SqlitePool, item_id: i64) -> Result<()> {
    sqlx::query("UPDATE items SET is_saved = 0 WHERE id = ?")
        .bind(item_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn get_item_url_and_title(pool: &SqlitePool, item_id: i64) -> Result<Option<(String, String)>> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT url, title FROM items WHERE id = ?")
            .bind(item_id)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

pub async fn mark_group_read(pool: &SqlitePool, group_id: i64, before: Option<i64>) -> Result<()> {
    if let Some(ts) = before {
        sqlx::query(
            "UPDATE items SET is_read = 1 WHERE feed_id IN (SELECT id FROM feeds WHERE group_id = ?) \
             AND COALESCE(published_at, created_at) < ?",
        )
        .bind(group_id)
        .bind(ts)
        .execute(pool)
        .await?;
    } else {
        sqlx::query(
            "UPDATE items SET is_read = 1 WHERE feed_id IN (SELECT id FROM feeds WHERE group_id = ?)",
        )
        .bind(group_id)
        .execute(pool)
        .await?;
    }
    Ok(())
}

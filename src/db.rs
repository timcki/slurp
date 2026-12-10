use anyhow::{Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::collections::HashMap;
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

/// One-time legacy bootstrap: if the DB has zero categories/feeds and the config
/// contains legacy [[groups]]/[[feeds]] sections, import them. Never deletes.
pub async fn bootstrap_from_legacy_config_if_empty(pool: &SqlitePool, config: &Config) -> Result<()> {
    if config.groups.is_empty() && config.feeds.is_empty() {
        return Ok(());
    }

    let (group_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM groups")
        .fetch_one(pool)
        .await?;
    let (feed_count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM feeds")
        .fetch_one(pool)
        .await?;

    if group_count > 0 || feed_count > 0 {
        tracing::info!("DB already has data, skipping legacy config bootstrap");
        return Ok(());
    }

    tracing::info!("DB empty, bootstrapping from legacy config sections");

    for group in &config.groups {
        sqlx::query("INSERT OR IGNORE INTO groups (name) VALUES (?)")
            .bind(&group.name)
            .execute(pool)
            .await?;
    }

    for feed in &config.feeds {
        let group_id: (i64,) = sqlx::query_as("SELECT id FROM groups WHERE name = ?")
            .bind(&feed.group)
            .fetch_one(pool)
            .await?;

        sqlx::query("INSERT OR IGNORE INTO feeds (url, group_id) VALUES (?, ?)")
            .bind(&feed.url)
            .bind(group_id.0)
            .execute(pool)
            .await?;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Categories (groups table)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct Category {
    pub id: i64,
    #[sqlx(rename = "name")]
    pub title: String,
}

#[derive(Debug, serde::Serialize)]
pub struct CategoryWithCounts {
    pub id: i64,
    pub title: String,
    pub feed_count: i64,
    pub total_unread: i64,
}

pub async fn get_categories(pool: &SqlitePool) -> Result<Vec<Category>> {
    let rows = sqlx::query_as::<_, Category>("SELECT id, name FROM groups ORDER BY name")
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

pub async fn get_categories_with_counts(pool: &SqlitePool) -> Result<Vec<CategoryWithCounts>> {
    let rows: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT g.id, g.name, \
         (SELECT COUNT(*) FROM feeds WHERE group_id = g.id) AS feed_count, \
         (SELECT COUNT(*) FROM items i JOIN feeds f ON i.feed_id = f.id WHERE f.group_id = g.id AND i.is_read = 0) AS total_unread \
         FROM groups g ORDER BY g.name",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, feed_count, total_unread)| CategoryWithCounts {
            id,
            title,
            feed_count,
            total_unread,
        })
        .collect())
}

pub async fn get_category(pool: &SqlitePool, id: i64) -> Result<Option<Category>> {
    let row = sqlx::query_as::<_, Category>("SELECT id, name FROM groups WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn create_category(pool: &SqlitePool, title: &str) -> Result<Category> {
    let result = sqlx::query("INSERT INTO groups (name) VALUES (?)")
        .bind(title)
        .execute(pool)
        .await?;
    Ok(Category {
        id: result.last_insert_rowid(),
        title: title.to_string(),
    })
}

pub async fn update_category(pool: &SqlitePool, id: i64, title: &str) -> Result<bool> {
    let result = sqlx::query("UPDATE groups SET name = ? WHERE id = ?")
        .bind(title)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete_category(pool: &SqlitePool, id: i64) -> Result<bool> {
    let result = sqlx::query("DELETE FROM groups WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn mark_all_category_entries_read(pool: &SqlitePool, category_id: i64) -> Result<()> {
    sqlx::query(
        "UPDATE items SET is_read = 1, changed_at = unixepoch() \
         WHERE is_read = 0 AND feed_id IN (SELECT id FROM feeds WHERE group_id = ?)",
    )
    .bind(category_id)
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Feeds
// ---------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedRow {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub site_url: String,
    pub favicon_id: Option<i64>,
    pub group_id: i64,
    pub last_fetched_at: Option<i64>,
}

/// Full feed info for API responses.
#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedWithCategory {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub site_url: String,
    pub favicon_id: Option<i64>,
    pub group_id: i64,
    pub last_fetched_at: Option<i64>,
    /// Fetch each new entry's page for its full content.
    pub crawler: bool,
    pub category_id: i64,
    pub category_title: String,
}

pub async fn get_feeds_with_categories(pool: &SqlitePool) -> Result<Vec<FeedWithCategory>> {
    let rows = sqlx::query_as::<_, FeedWithCategory>(
        "SELECT f.id, f.url, f.title, f.site_url, f.favicon_id, f.group_id, f.last_fetched_at, f.crawler, \
         g.id AS category_id, g.name AS category_title \
         FROM feeds f JOIN groups g ON f.group_id = g.id ORDER BY f.title",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_feed_with_category(pool: &SqlitePool, id: i64) -> Result<Option<FeedWithCategory>> {
    let row = sqlx::query_as::<_, FeedWithCategory>(
        "SELECT f.id, f.url, f.title, f.site_url, f.favicon_id, f.group_id, f.last_fetched_at, f.crawler, \
         g.id AS category_id, g.name AS category_title \
         FROM feeds f JOIN groups g ON f.group_id = g.id WHERE f.id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn get_category_feeds(pool: &SqlitePool, category_id: i64) -> Result<Vec<FeedWithCategory>> {
    let rows = sqlx::query_as::<_, FeedWithCategory>(
        "SELECT f.id, f.url, f.title, f.site_url, f.favicon_id, f.group_id, f.last_fetched_at, f.crawler, \
         g.id AS category_id, g.name AS category_title \
         FROM feeds f JOIN groups g ON f.group_id = g.id WHERE f.group_id = ? ORDER BY f.title",
    )
    .bind(category_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn create_feed(
    pool: &SqlitePool,
    feed_url: &str,
    category_id: i64,
    crawler: bool,
) -> Result<i64> {
    // asking for the crawler settles it; otherwise the fetcher decides.
    let result = sqlx::query("INSERT INTO feeds (url, group_id, crawler, crawler_decided) VALUES (?, ?, ?, ?)")
        .bind(feed_url)
        .bind(category_id)
        .bind(crawler)
        .bind(crawler)
        .execute(pool)
        .await?;
    Ok(result.last_insert_rowid())
}

pub async fn update_feed(
    pool: &SqlitePool,
    id: i64,
    title: Option<&str>,
    feed_url: Option<&str>,
    site_url: Option<&str>,
    category_id: Option<i64>,
    crawler: Option<bool>,
) -> Result<bool> {
    // Build SET clauses dynamically
    let mut sets = Vec::new();
    if title.is_some() {
        sets.push("title = ?");
    }
    if feed_url.is_some() {
        sets.push("url = ?");
    }
    if site_url.is_some() {
        sets.push("site_url = ?");
    }
    if category_id.is_some() {
        sets.push("group_id = ?");
    }
    if crawler.is_some() {
        sets.push("crawler = ?");
        // the user's choice stands; the fetcher no longer decides.
        sets.push("crawler_decided = 1");
    }
    if sets.is_empty() {
        return Ok(false);
    }
    let sql = format!("UPDATE feeds SET {} WHERE id = ?", sets.join(", "));
    let mut query = sqlx::query(&sql);
    if let Some(v) = title {
        query = query.bind(v);
    }
    if let Some(v) = feed_url {
        query = query.bind(v);
    }
    if let Some(v) = site_url {
        query = query.bind(v);
    }
    if let Some(v) = category_id {
        query = query.bind(v);
    }
    if let Some(v) = crawler {
        query = query.bind(v);
    }
    query = query.bind(id);
    let result = query.execute(pool).await?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete_feed(pool: &SqlitePool, id: i64) -> Result<bool> {
    let result = sqlx::query("DELETE FROM feeds WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn mark_all_feed_entries_read(pool: &SqlitePool, feed_id: i64) -> Result<()> {
    sqlx::query(
        "UPDATE items SET is_read = 1, changed_at = unixepoch() WHERE is_read = 0 AND feed_id = ?",
    )
    .bind(feed_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_feed_counters(pool: &SqlitePool) -> Result<(HashMap<i64, i64>, HashMap<i64, i64>)> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT f.id, \
         COALESCE(SUM(CASE WHEN i.is_read = 1 THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN i.is_read = 0 THEN 1 ELSE 0 END), 0) \
         FROM feeds f LEFT JOIN items i ON i.feed_id = f.id GROUP BY f.id",
    )
    .fetch_all(pool)
    .await?;

    let mut reads = HashMap::new();
    let mut unreads = HashMap::new();
    for (feed_id, read_count, unread_count) in rows {
        reads.insert(feed_id, read_count);
        unreads.insert(feed_id, unread_count);
    }
    Ok((reads, unreads))
}

// ---------------------------------------------------------------------------
// Entries (items table)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EntryRow {
    pub id: i64,
    pub feed_id: i64,
    pub title: String,
    pub author: String,
    pub content: String,
    pub url: String,
    pub image_url: String,
    pub is_read: i32,
    pub is_starred: i32,
    pub published_at: Option<i64>,
    pub created_at: i64,
    pub changed_at: i64,
    /// Whether the entry's page was fetched: 0 not yet, 1 fetched, 2 failed.
    pub crawled: i64,
    // join fields
    pub feed_title: String,
    pub feed_url: String,
    pub feed_site_url: String,
    // needed so the `feed` object nested inside an entry can be serialised with
    // the exact same shape as a top-level /v1/feeds object. clients that decode
    // both with one model break otherwise.
    pub feed_checked_at: Option<i64>,
    pub feed_favicon_id: Option<i64>,
    pub feed_crawler: bool,
    pub category_id: i64,
    pub category_title: String,
}

/// Column list shared by every EntryRow query, so the nested feed object can
/// never drift out of sync with FeedResponse.
const ENTRY_SELECT: &str = "SELECT i.id, i.feed_id, i.title, i.author, i.content, i.url, i.image_url, i.is_read, i.is_starred, \
     i.published_at, i.created_at, i.changed_at, i.crawled, \
     f.title AS feed_title, f.url AS feed_url, f.site_url AS feed_site_url, \
     f.last_fetched_at AS feed_checked_at, f.favicon_id AS feed_favicon_id, \
     f.crawler AS feed_crawler, \
     g.id AS category_id, g.name AS category_title";

/// Filter/pagination parameters for entry queries.
#[derive(Debug, Default)]
pub struct EntryFilter {
    pub status: Option<String>,       // "read", "unread", "removed"
    pub feed_id: Option<i64>,
    pub category_id: Option<i64>,
    pub starred: Option<bool>,
    pub search: Option<String>,
    pub after: Option<i64>,            // unix timestamp (changed_at)
    pub after_entry_id: Option<i64>,
    pub before: Option<i64>,           // unix timestamp (changed_at)
    pub before_entry_id: Option<i64>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub order: Option<String>,         // "id", "status", "published_at", "created_at", "category_title", "category_id"
    pub direction: Option<String>,     // "asc", "desc"
}

pub async fn get_entry(pool: &SqlitePool, id: i64) -> Result<Option<EntryRow>> {
    let sql = format!(
        "{ENTRY_SELECT} \
         FROM items i \
         JOIN feeds f ON i.feed_id = f.id \
         JOIN groups g ON f.group_id = g.id \
         WHERE i.id = ?"
    );
    let row = sqlx::query_as::<_, EntryRow>(&sql)
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn get_entries_filtered(pool: &SqlitePool, filter: &EntryFilter) -> Result<(i64, Vec<EntryRow>)> {
    let base_from = "FROM items i \
         JOIN feeds f ON i.feed_id = f.id \
         JOIN groups g ON f.group_id = g.id";

    let mut where_parts: Vec<String> = Vec::new();

    if let Some(ref status) = filter.status {
        match status.as_str() {
            "read" => where_parts.push("i.is_read = 1".to_string()),
            "unread" => where_parts.push("i.is_read = 0".to_string()),
            _ => {} // "removed" not supported, ignore
        }
    }
    if let Some(feed_id) = filter.feed_id {
        where_parts.push(format!("i.feed_id = {feed_id}"));
    }
    if let Some(category_id) = filter.category_id {
        where_parts.push(format!("f.group_id = {category_id}"));
    }
    if let Some(starred) = filter.starred {
        where_parts.push(format!("i.is_starred = {}", if starred { 1 } else { 0 }));
    }
    if let Some(after) = filter.after {
        where_parts.push(format!("i.changed_at > {after}"));
    }
    if let Some(id) = filter.after_entry_id {
        where_parts.push(format!("i.id > {id}"));
    }
    if let Some(before) = filter.before {
        where_parts.push(format!("i.changed_at < {before}"));
    }
    if let Some(id) = filter.before_entry_id {
        where_parts.push(format!("i.id < {id}"));
    }

    let where_clause = if where_parts.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", where_parts.join(" AND "))
    };

    // Count query
    let count_sql = format!("SELECT COUNT(*) {base_from}{where_clause}");
    let total: (i64,) = if let Some(ref search) = filter.search {
        let search_clause = if where_clause.is_empty() {
            " WHERE (i.title LIKE '%' || ? || '%' OR i.content LIKE '%' || ? || '%')"
        } else {
            " AND (i.title LIKE '%' || ? || '%' OR i.content LIKE '%' || ? || '%')"
        };
        let sql = format!("SELECT COUNT(*) {base_from}{where_clause}{search_clause}");
        sqlx::query_as(&sql)
            .bind(search)
            .bind(search)
            .fetch_one(pool)
            .await?
    } else {
        sqlx::query_as(&count_sql).fetch_one(pool).await?
    };

    // Order
    let order_col = match filter.order.as_deref() {
        Some("status") => "i.is_read",
        Some("published_at") => "COALESCE(i.published_at, i.created_at)",
        Some("created_at") => "i.created_at",
        Some("category_title") => "category_title",
        Some("category_id") => "g.id",
        _ => "i.id",
    };
    let direction = match filter.direction.as_deref() {
        Some("asc") => "ASC",
        _ => "DESC",
    };

    let limit = filter.limit.unwrap_or(100).min(500).max(1);
    let offset = filter.offset.unwrap_or(0).max(0);

    let select = ENTRY_SELECT;

    let entries_sql = if let Some(ref _search) = filter.search {
        let search_clause = if where_clause.is_empty() {
            " WHERE (i.title LIKE '%' || ? || '%' OR i.content LIKE '%' || ? || '%')"
        } else {
            " AND (i.title LIKE '%' || ? || '%' OR i.content LIKE '%' || ? || '%')"
        };
        format!(
            "{select} {base_from}{where_clause}{search_clause} ORDER BY {order_col} {direction} LIMIT {limit} OFFSET {offset}"
        )
    } else {
        format!(
            "{select} {base_from}{where_clause} ORDER BY {order_col} {direction} LIMIT {limit} OFFSET {offset}"
        )
    };

    let entries: Vec<EntryRow> = if let Some(ref search) = filter.search {
        sqlx::query_as::<_, EntryRow>(&entries_sql)
            .bind(search)
            .bind(search)
            .fetch_all(pool)
            .await?
    } else {
        sqlx::query_as::<_, EntryRow>(&entries_sql)
            .fetch_all(pool)
            .await?
    };

    Ok((total.0, entries))
}

pub async fn update_entries_status(pool: &SqlitePool, entry_ids: &[i64], status: &str) -> Result<()> {
    if entry_ids.is_empty() {
        return Ok(());
    }
    let is_read = match status {
        "read" => 1,
        "unread" => 0,
        _ => return Ok(()),
    };
    let placeholders: Vec<String> = entry_ids.iter().map(|_| "?".to_string()).collect();
    let sql = format!(
        "UPDATE items SET is_read = {is_read}, changed_at = unixepoch() WHERE id IN ({})",
        placeholders.join(",")
    );
    let mut query = sqlx::query(&sql);
    for id in entry_ids {
        query = query.bind(id);
    }
    query.execute(pool).await?;
    Ok(())
}

pub async fn toggle_entry_starred(pool: &SqlitePool, id: i64) -> Result<bool> {
    // Returns the new starred state
    let result = sqlx::query(
        "UPDATE items SET is_starred = 1 - is_starred, changed_at = unixepoch() WHERE id = ?",
    )
    .bind(id)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        return Ok(false);
    }
    // Fetch new state
    let row: Option<(i32,)> = sqlx::query_as("SELECT is_starred FROM items WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.0 == 1).unwrap_or(false))
}

// ---------------------------------------------------------------------------
// Icons (favicons table)
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
pub struct IconRow {
    pub id: i64,
    pub data: String,
}

pub async fn get_icon_by_id(pool: &SqlitePool, id: i64) -> Result<Option<IconRow>> {
    let row = sqlx::query_as::<_, IconRow>("SELECT id, data FROM favicons WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn get_icon_by_feed_id(pool: &SqlitePool, feed_id: i64) -> Result<Option<IconRow>> {
    let row = sqlx::query_as::<_, IconRow>(
        "SELECT fav.id, fav.data FROM favicons fav \
         JOIN feeds f ON f.favicon_id = fav.id WHERE f.id = ?",
    )
    .bind(feed_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

// ---------------------------------------------------------------------------
// Fetcher queries (kept from original)
// ---------------------------------------------------------------------------

#[derive(sqlx::FromRow)]
pub struct FetcherFeed {
    pub id: i64,
    pub url: String,
    pub favicon_id: Option<i64>,
    pub crawler: bool,
    /// False until the user or the fetcher has settled `crawler`.
    pub crawler_decided: bool,
}

pub async fn get_all_feeds(pool: &SqlitePool) -> Result<Vec<FetcherFeed>> {
    let feeds = sqlx::query_as::<_, FetcherFeed>("SELECT id, url, favicon_id, crawler, crawler_decided FROM feeds")
        .fetch_all(pool)
        .await?;
    Ok(feeds)
}

pub async fn get_single_feed_for_fetch(pool: &SqlitePool, feed_id: i64) -> Result<Option<FetcherFeed>> {
    let feed = sqlx::query_as::<_, FetcherFeed>("SELECT id, url, favicon_id, crawler, crawler_decided FROM feeds WHERE id = ?")
        .bind(feed_id)
        .fetch_optional(pool)
        .await?;
    Ok(feed)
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
    image_url: &str,
    published_at: Option<i64>,
) -> Result<()> {
    sqlx::query(
        // changed_at MUST be set here. the column defaults to 0, and the
        // Miniflux `?after=` / `?before=` params filter on it, so an entry left
        // at 0 is invisible to every incremental-sync request a client makes.
        "INSERT OR IGNORE INTO items (feed_id, guid, title, author, url, content, image_url, published_at, changed_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, unixepoch())",
    )
    .bind(feed_id)
    .bind(guid)
    .bind(title)
    .bind(author)
    .bind(url)
    .bind(content)
    .bind(image_url)
    .bind(published_at)
    .execute(pool)
    .await?;

    // entries stored before pictures were kept get theirs on the next fetch
    // that still lists them. changed_at moves so incremental sync sees it.
    if !image_url.is_empty() {
        sqlx::query(
            "UPDATE items SET image_url = ?, changed_at = unixepoch() WHERE guid = ? AND image_url = ''",
        )
        .bind(image_url)
        .bind(guid)
        .execute(pool)
        .await?;
    }
    Ok(())
}

pub async fn item_exists(pool: &SqlitePool, guid: &str) -> Result<bool> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT id FROM items WHERE guid = ?")
        .bind(guid)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

/// Settle whether a feed crawls, from the fetcher's own check.
pub async fn decide_feed_crawler(pool: &SqlitePool, feed_id: i64, crawler: bool) -> Result<()> {
    // a choice the user made in the meantime wins.
    sqlx::query("UPDATE feeds SET crawler = ?, crawler_decided = 1 WHERE id = ? AND crawler_decided = 0")
        .bind(crawler)
        .bind(feed_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// An entry whose page has not been fetched yet.
#[derive(sqlx::FromRow)]
pub struct UncrawledItem {
    pub id: i64,
    pub url: String,
    pub content: String,
}

/// A feed's entries that still wait for their page, unread and newest first.
pub async fn get_uncrawled_items(pool: &SqlitePool, feed_id: i64, limit: i64) -> Result<Vec<UncrawledItem>> {
    let items = sqlx::query_as::<_, UncrawledItem>(
        "SELECT id, url, content FROM items WHERE feed_id = ? AND crawled = 0 AND url != '' \
         ORDER BY is_read, published_at DESC LIMIT ?",
    )
    .bind(feed_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(items)
}

/// The same, shortest first: where a feed's stubs are, when it otherwise
/// sends whole articles.
pub async fn get_shortest_uncrawled_items(pool: &SqlitePool, feed_id: i64, limit: i64) -> Result<Vec<UncrawledItem>> {
    let items = sqlx::query_as::<_, UncrawledItem>(
        "SELECT id, url, content FROM items WHERE feed_id = ? AND crawled = 0 AND url != '' \
         ORDER BY length(content), published_at DESC LIMIT ?",
    )
    .bind(feed_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(items)
}

/// A feed's newest stored entries, as their address and content.
pub async fn get_recent_item_contents(pool: &SqlitePool, feed_id: i64, limit: i64) -> Result<Vec<(String, String)>> {
    let items = sqlx::query_as::<_, (String, String)>(
        "SELECT url, content FROM items WHERE feed_id = ? ORDER BY id DESC LIMIT ?",
    )
    .bind(feed_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(items)
}

/// Record that an entry's page was fetched, or that fetching it failed.
pub async fn set_item_crawled(pool: &SqlitePool, id: i64, fetched: bool) -> Result<()> {
    // a failure changes what clients are told (`unreadable`), so it moves
    // changed_at for incremental sync to pick it up.
    sqlx::query("UPDATE items SET crawled = ?1, changed_at = CASE WHEN ?1 = 2 THEN unixepoch() ELSE changed_at END WHERE id = ?2")
        .bind(if fetched { 1 } else { 2 })
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The same, for an entry known by its guid.
pub async fn set_guid_crawled(pool: &SqlitePool, guid: &str, fetched: bool) -> Result<()> {
    sqlx::query("UPDATE items SET crawled = ?1, changed_at = CASE WHEN ?1 = 2 THEN unixepoch() ELSE changed_at END WHERE guid = ?2")
        .bind(if fetched { 1 } else { 2 })
        .bind(guid)
        .execute(pool)
        .await?;
    Ok(())
}

/// Replace an entry's content, e.g. with the full article from its page.
pub async fn update_entry_content(pool: &SqlitePool, id: i64, content: &str) -> Result<()> {
    // changed_at moves so incremental sync picks the new content up.
    sqlx::query("UPDATE items SET content = ?, changed_at = unixepoch() WHERE id = ?")
        .bind(content)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Give an entry a picture if it has none yet.
pub async fn set_entry_image_if_missing(pool: &SqlitePool, id: i64, image_url: &str) -> Result<()> {
    sqlx::query("UPDATE items SET image_url = ?, changed_at = unixepoch() WHERE id = ? AND image_url = ''")
        .bind(image_url)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// OPML export
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
pub struct FeedExportRow {
    pub feed_title: String,
    pub feed_url: String,
    pub site_url: String,
    pub category_name: String,
}

pub async fn get_feeds_for_export(pool: &SqlitePool) -> Result<Vec<FeedExportRow>> {
    let rows = sqlx::query_as::<_, FeedExportRow>(
        "SELECT f.title AS feed_title, f.url AS feed_url, f.site_url, g.name AS category_name \
         FROM feeds f JOIN groups g ON f.group_id = g.id ORDER BY g.name, f.title",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Feed existence check
// ---------------------------------------------------------------------------

pub async fn feed_exists(pool: &SqlitePool, id: i64) -> Result<bool> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT id FROM feeds WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

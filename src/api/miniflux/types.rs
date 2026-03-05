use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::db;

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct UserResponse {
    pub id: i64,
    pub username: String,
    pub is_admin: bool,
    pub theme: String,
    pub language: String,
    pub timezone: String,
    pub entry_sorting_direction: String,
    pub entries_per_page: i64,
}

impl Default for UserResponse {
    fn default() -> Self {
        Self {
            id: 1,
            username: "admin".to_string(),
            is_admin: true,
            theme: "light_serif".to_string(),
            language: "en_US".to_string(),
            timezone: "UTC".to_string(),
            entry_sorting_direction: "desc".to_string(),
            entries_per_page: 100,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CategoryResponse {
    pub id: i64,
    pub title: String,
    pub user_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_unread: Option<i64>,
}

impl From<db::Category> for CategoryResponse {
    fn from(c: db::Category) -> Self {
        Self {
            id: c.id,
            title: c.title,
            user_id: 1,
            feed_count: None,
            total_unread: None,
        }
    }
}

impl From<db::CategoryWithCounts> for CategoryResponse {
    fn from(c: db::CategoryWithCounts) -> Self {
        Self {
            id: c.id,
            title: c.title,
            user_id: 1,
            feed_count: Some(c.feed_count),
            total_unread: Some(c.total_unread),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct FeedResponse {
    pub id: i64,
    pub user_id: i64,
    pub feed_url: String,
    pub site_url: String,
    pub title: String,
    pub checked_at: String,
    pub parsing_error_count: i64,
    pub parsing_error_message: String,
    pub category: CategoryResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<FeedIconRef>,
}

#[derive(Debug, Serialize)]
pub struct FeedIconRef {
    pub feed_id: i64,
    pub icon_id: i64,
}

impl From<db::FeedWithCategory> for FeedResponse {
    fn from(f: db::FeedWithCategory) -> Self {
        let checked_at = if let Some(ts) = f.last_fetched_at {
            chrono::DateTime::from_timestamp(ts, 0)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let icon = f.favicon_id.map(|icon_id| FeedIconRef {
            feed_id: f.id,
            icon_id,
        });
        Self {
            id: f.id,
            user_id: 1,
            feed_url: f.url,
            site_url: f.site_url,
            title: f.title,
            checked_at,
            parsing_error_count: 0,
            parsing_error_message: String::new(),
            category: CategoryResponse {
                id: f.category_id,
                title: f.category_title,
                user_id: 1,
                feed_count: None,
                total_unread: None,
            },
            icon,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct EntryResponse {
    pub id: i64,
    pub user_id: i64,
    pub feed_id: i64,
    pub status: String,
    pub hash: String,
    pub title: String,
    pub url: String,
    pub author: String,
    pub content: String,
    pub published_at: String,
    pub created_at: String,
    pub changed_at: String,
    pub starred: bool,
    pub reading_time: i64,
    pub feed: EntryFeedRef,
}

#[derive(Debug, Serialize)]
pub struct EntryFeedRef {
    pub id: i64,
    pub user_id: i64,
    pub feed_url: String,
    pub site_url: String,
    pub title: String,
    pub category: CategoryResponse,
}

impl From<db::EntryRow> for EntryResponse {
    fn from(e: db::EntryRow) -> Self {
        let status = if e.is_read == 1 { "read" } else { "unread" }.to_string();
        let published_at = chrono::DateTime::from_timestamp(
            e.published_at.unwrap_or(e.created_at),
            0,
        )
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default();
        let created_at = chrono::DateTime::from_timestamp(e.created_at, 0)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default();
        let changed_at = chrono::DateTime::from_timestamp(e.changed_at, 0)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_default();

        // Simple reading time estimate: ~200 words/min
        let word_count = e.content.split_whitespace().count() as i64;
        let reading_time = (word_count / 200).max(1);

        Self {
            id: e.id,
            user_id: 1,
            feed_id: e.feed_id,
            status,
            hash: format!("{:x}", md5::compute(format!("{}:{}", e.feed_id, e.url))),
            title: e.title,
            url: e.url,
            author: e.author,
            content: e.content,
            published_at,
            created_at,
            changed_at,
            starred: e.is_starred == 1,
            reading_time,
            feed: EntryFeedRef {
                id: e.feed_id,
                user_id: 1,
                feed_url: e.feed_url,
                site_url: e.feed_site_url,
                title: e.feed_title,
                category: CategoryResponse {
                    id: e.category_id,
                    title: e.category_title,
                    user_id: 1,
                    feed_count: None,
                    total_unread: None,
                },
            },
        }
    }
}

#[derive(Debug, Serialize)]
pub struct EntriesResponse {
    pub total: i64,
    pub entries: Vec<EntryResponse>,
}

#[derive(Debug, Serialize)]
pub struct IconResponse {
    pub id: i64,
    pub data: String,
    pub mime_type: String,
}

impl From<db::IconRow> for IconResponse {
    fn from(icon: db::IconRow) -> Self {
        // Data stored as "mime;base64,DATA"
        let (mime, data) = if let Some(pos) = icon.data.find(";base64,") {
            (
                icon.data[..pos].to_string(),
                icon.data[pos + 8..].to_string(),
            )
        } else {
            ("image/x-icon".to_string(), icon.data)
        };
        Self {
            id: icon.id,
            data,
            mime_type: mime,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct FeedCountersResponse {
    pub reads: HashMap<String, i64>,
    pub unreads: HashMap<String, i64>,
}

#[derive(Debug, Serialize)]
pub struct VersionResponse {
    pub version: String,
}

#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error_message: String,
}

// ---------------------------------------------------------------------------
// Request types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreateCategoryRequest {
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCategoryRequest {
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateFeedRequest {
    pub feed_url: String,
    pub category_id: i64,
}

#[derive(Debug, Deserialize)]
pub struct UpdateFeedRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub feed_url: Option<String>,
    #[serde(default)]
    pub site_url: Option<String>,
    #[serde(default)]
    pub category_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateEntriesRequest {
    pub entry_ids: Vec<i64>,
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct EntryQueryParams {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub feed_id: Option<i64>,
    #[serde(default)]
    pub category_id: Option<i64>,
    #[serde(default)]
    pub starred: Option<bool>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub after: Option<i64>,
    #[serde(default)]
    pub after_entry_id: Option<i64>,
    #[serde(default)]
    pub before: Option<i64>,
    #[serde(default)]
    pub before_entry_id: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    #[serde(default)]
    pub order: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
}

impl From<EntryQueryParams> for db::EntryFilter {
    fn from(p: EntryQueryParams) -> Self {
        Self {
            status: p.status,
            feed_id: p.feed_id,
            category_id: p.category_id,
            starred: p.starred,
            search: p.search,
            after: p.after,
            after_entry_id: p.after_entry_id,
            before: p.before,
            before_entry_id: p.before_entry_id,
            limit: p.limit,
            offset: p.offset,
            order: p.order,
            direction: p.direction,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CategoryQueryParams {
    #[serde(default)]
    pub counts: Option<bool>,
}

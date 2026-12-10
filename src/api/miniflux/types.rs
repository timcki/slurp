use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::{db, extract};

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

/// RFC3339 rendering of a unix timestamp. Never returns an empty string: a
/// client decoding this into a non-optional date type throws on `""`, and a
/// single such feed aborts the decode of the whole `/v1/feeds` array.
fn rfc3339(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .unwrap_or_else(|| chrono::DateTime::from_timestamp(0, 0).expect("epoch is valid"))
        .to_rfc3339()
}

/// A feed that has never been fetched still needs a parseable timestamp.
fn rfc3339_opt(ts: Option<i64>) -> String {
    rfc3339(ts.unwrap_or(0))
}

impl CategoryResponse {
    /// The category as embedded in a feed object: Miniflux omits the counts there.
    fn plain(id: i64, title: String) -> Self {
        Self {
            id,
            title,
            user_id: 1,
            feed_count: None,
            total_unread: None,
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
    pub description: String,
    pub checked_at: String,
    pub next_check_at: String,
    pub etag_header: String,
    pub last_modified_header: String,
    pub parsing_error_count: i64,
    pub parsing_error_message: String,
    pub scraper_rules: String,
    pub rewrite_rules: String,
    pub urlrewrite_rules: String,
    pub blocklist_rules: String,
    pub keeplist_rules: String,
    pub crawler: bool,
    pub user_agent: String,
    pub cookie: String,
    pub username: String,
    pub password: String,
    pub disabled: bool,
    pub no_media_player: bool,
    pub ignore_http_cache: bool,
    pub allow_self_signed_certificates: bool,
    pub fetch_via_proxy: bool,
    pub hide_globally: bool,
    pub category: CategoryResponse,
    /// Always serialised: `null` rather than an absent key, so the object
    /// shape is identical across every element of the array.
    pub icon: Option<FeedIconRef>,
}

#[derive(Debug, Serialize)]
pub struct FeedIconRef {
    pub feed_id: i64,
    pub icon_id: i64,
}

impl FeedResponse {
    /// Single constructor for both the top-level `/v1/feeds` objects and the
    /// `feed` object nested inside an entry, so the two can't drift apart.
    fn build(
        id: i64,
        feed_url: String,
        site_url: String,
        title: String,
        checked_at: Option<i64>,
        favicon_id: Option<i64>,
        crawler: bool,
        category: CategoryResponse,
    ) -> Self {
        Self {
            id,
            user_id: 1,
            feed_url,
            site_url,
            title,
            description: String::new(),
            checked_at: rfc3339_opt(checked_at),
            next_check_at: rfc3339(0),
            etag_header: String::new(),
            last_modified_header: String::new(),
            // slurp has no per-feed error column yet; see fetcher.rs.
            parsing_error_count: 0,
            parsing_error_message: String::new(),
            scraper_rules: String::new(),
            rewrite_rules: String::new(),
            urlrewrite_rules: String::new(),
            blocklist_rules: String::new(),
            keeplist_rules: String::new(),
            crawler,
            user_agent: String::new(),
            cookie: String::new(),
            username: String::new(),
            password: String::new(),
            disabled: false,
            no_media_player: false,
            ignore_http_cache: false,
            allow_self_signed_certificates: false,
            fetch_via_proxy: false,
            hide_globally: false,
            category,
            icon: favicon_id.map(|icon_id| FeedIconRef {
                feed_id: id,
                icon_id,
            }),
        }
    }
}

impl From<db::FeedWithCategory> for FeedResponse {
    fn from(f: db::FeedWithCategory) -> Self {
        Self::build(
            f.id,
            f.url,
            f.site_url,
            f.title,
            f.last_fetched_at,
            f.favicon_id,
            f.crawler,
            CategoryResponse::plain(f.category_id, f.category_title),
        )
    }
}

#[derive(Debug, Serialize)]
pub struct EnclosureResponse {
    pub id: i64,
    pub user_id: i64,
    pub entry_id: i64,
    pub url: String,
    pub mime_type: String,
    pub size: i64,
    pub media_progression: i64,
}

/// The entry's picture as Miniflux reports attachments, so clients that show
/// image enclosures pick it up unchanged.
fn entry_enclosures(entry_id: i64, image_url: &str) -> Vec<EnclosureResponse> {
    if image_url.is_empty() {
        return Vec::new();
    }
    let path = image_url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let mime_type = [
        (".png", "image/png"),
        (".webp", "image/webp"),
        (".gif", "image/gif"),
        (".avif", "image/avif"),
        (".jpg", "image/jpeg"),
        (".jpeg", "image/jpeg"),
    ]
    .iter()
    .find(|(ext, _)| path.ends_with(ext))
    .map_or("image/*", |(_, mime)| mime);
    vec![EnclosureResponse {
        id: entry_id,
        user_id: 1,
        entry_id,
        url: image_url.to_string(),
        mime_type: mime_type.to_string(),
        size: 0,
        media_progression: 0,
    }]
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
    pub comments_url: String,
    pub author: String,
    pub content: String,
    pub published_at: String,
    pub created_at: String,
    pub changed_at: String,
    pub share_code: String,
    pub starred: bool,
    pub reading_time: i64,
    /// Always an array, never absent and never `null`: a client with a
    /// non-optional `[Enclosure]` field fails to decode both of those.
    pub enclosures: Vec<EnclosureResponse>,
    pub tags: Vec<String>,
    /// Full feed shape, identical to a `/v1/feeds` element.
    pub feed: FeedResponse,
    /// Not Miniflux's: slurp could not read the article's page and has
    /// little more than a link, so a client may as well open the page.
    pub unreadable: bool,
}

impl From<db::EntryRow> for EntryResponse {
    fn from(e: db::EntryRow) -> Self {
        let status = if e.is_read == 1 { "read" } else { "unread" }.to_string();

        let reading_time = reading_time(&e.content);
        // a page that is yet to be fetched may still bring the article.
        let unreadable = e.crawled == 2 && extract::is_bare(&e.content);

        Self {
            id: e.id,
            user_id: 1,
            feed_id: e.feed_id,
            status,
            hash: format!("{:x}", md5::compute(format!("{}:{}", e.feed_id, e.url))),
            title: e.title,
            url: e.url,
            comments_url: String::new(),
            author: e.author,
            content: e.content,
            published_at: rfc3339(e.published_at.unwrap_or(e.created_at)),
            created_at: rfc3339(e.created_at),
            changed_at: rfc3339(e.changed_at),
            share_code: String::new(),
            starred: e.is_starred == 1,
            reading_time,
            enclosures: entry_enclosures(e.id, &e.image_url),
            tags: Vec::new(),
            feed: FeedResponse::build(
                e.feed_id,
                e.feed_url,
                e.feed_site_url,
                e.feed_title,
                e.feed_checked_at,
                e.feed_favicon_id,
                e.feed_crawler,
                CategoryResponse::plain(e.category_id, e.category_title),
            ),
            unreadable,
        }
    }
}

/// Simple reading time estimate: ~200 words/min. Miniflux rounds up, so a
/// non-empty entry is never below 1, and an empty one is 0.
pub fn reading_time(content: &str) -> i64 {
    content.split_whitespace().count().div_ceil(200) as i64
}

#[derive(Debug, Serialize)]
pub struct FetchContentResponse {
    pub content: String,
    pub reading_time: i64,
}

#[derive(Debug, Deserialize)]
pub struct FetchContentParams {
    /// Store the fetched content on the entry as well as returning it.
    #[serde(default)]
    pub update_content: bool,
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
        // stored as "mime;base64,DATA", which is exactly what Miniflux puts in
        // `data`: it does NOT strip the prefix. clients build an image source
        // straight from this string, so keep it intact and only derive
        // `mime_type` alongside it.
        let (mime, data) = if let Some(pos) = icon.data.find(";base64,") {
            (icon.data[..pos].to_string(), icon.data.clone())
        } else {
            (
                "image/x-icon".to_string(),
                format!("image/x-icon;base64,{}", icon.data),
            )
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

/// Miniflux version slurp claims API compatibility with.
///
/// Reporting slurp's own `0.3.0` here breaks any client that gates features on
/// a `>= 2.x` version check: it looks like a Miniflux from before most of the
/// API existed. slurp's real version is reported in `commit` instead, and this
/// can be overridden with SLURP_MINIFLUX_VERSION.
pub const MINIFLUX_COMPAT_VERSION: &str = "2.2.15";

#[derive(Debug, Serialize)]
pub struct VersionResponse {
    pub version: String,
    pub commit: String,
    pub build_date: String,
    pub go_version: String,
    pub compiler: String,
    pub arch: String,
    pub os: String,
}

impl Default for VersionResponse {
    fn default() -> Self {
        Self {
            version: std::env::var("SLURP_MINIFLUX_VERSION")
                .unwrap_or_else(|_| MINIFLUX_COMPAT_VERSION.to_string()),
            commit: format!("slurp-{}", env!("CARGO_PKG_VERSION")),
            build_date: "unknown".to_string(),
            go_version: "n/a".to_string(),
            compiler: "rustc".to_string(),
            arch: std::env::consts::ARCH.to_string(),
            os: std::env::consts::OS.to_string(),
        }
    }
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
    #[serde(default)]
    pub crawler: bool,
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
    #[serde(default)]
    pub crawler: Option<bool>,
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

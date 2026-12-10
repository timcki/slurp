use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use std::collections::HashMap;
use tracing::warn;

use crate::{db, extract};
use crate::server::AppState;
use super::types::*;

// ---------------------------------------------------------------------------
// User
// ---------------------------------------------------------------------------

pub async fn get_me() -> Json<UserResponse> {
    Json(UserResponse::default())
}

// ---------------------------------------------------------------------------
// Categories
// ---------------------------------------------------------------------------

pub async fn get_categories(
    State(state): State<AppState>,
    Query(params): Query<CategoryQueryParams>,
) -> Result<Json<Vec<CategoryResponse>>, StatusCode> {
    if params.counts.unwrap_or(false) {
        let cats = db::get_categories_with_counts(&state.pool)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(Json(cats.into_iter().map(CategoryResponse::from).collect()))
    } else {
        let cats = db::get_categories(&state.pool)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(Json(cats.into_iter().map(CategoryResponse::from).collect()))
    }
}

pub async fn create_category(
    State(state): State<AppState>,
    Json(req): Json<CreateCategoryRequest>,
) -> Result<(StatusCode, Json<CategoryResponse>), (StatusCode, Json<ErrorResponse>)> {
    if req.title.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error_message: "The title is mandatory".to_string(),
            }),
        ));
    }
    let cat = db::create_category(&state.pool, req.title.trim())
        .await
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error_message: "A category with this title already exists".to_string(),
                }),
            )
        })?;
    Ok((StatusCode::CREATED, Json(CategoryResponse::from(cat))))
}

pub async fn update_category(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateCategoryRequest>,
) -> Result<Json<CategoryResponse>, (StatusCode, Json<ErrorResponse>)> {
    if req.title.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error_message: "The title is mandatory".to_string(),
            }),
        ));
    }
    let updated = db::update_category(&state.pool, id, req.title.trim())
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to update category".to_string(),
                }),
            )
        })?;
    if !updated {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Category not found".to_string(),
            }),
        ));
    }
    let cat = db::get_category(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch category".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Category not found".to_string(),
            }),
        ))?;
    Ok(Json(CategoryResponse::from(cat)))
}

pub async fn delete_category(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let deleted = db::delete_category(&state.pool, id).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error_message: "Unable to delete category".to_string(),
            }),
        )
    })?;
    if !deleted {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Category not found".to_string(),
            }),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn mark_category_entries_as_read(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, StatusCode> {
    db::mark_all_category_entries_read(&state.pool, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_category_entries(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(params): Query<EntryQueryParams>,
) -> Result<Json<EntriesResponse>, StatusCode> {
    let mut filter: db::EntryFilter = params.into();
    filter.category_id = Some(id);
    let (total, entries) = db::get_entries_filtered(&state.pool, &filter)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(EntriesResponse {
        total,
        entries: entries.into_iter().map(EntryResponse::from).collect(),
    }))
}

pub async fn get_category_feeds(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<FeedResponse>>, StatusCode> {
    let feeds = db::get_category_feeds(&state.pool, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(feeds.into_iter().map(FeedResponse::from).collect()))
}

// ---------------------------------------------------------------------------
// Feeds
// ---------------------------------------------------------------------------

pub async fn get_feeds(
    State(state): State<AppState>,
) -> Result<Json<Vec<FeedResponse>>, StatusCode> {
    let feeds = db::get_feeds_with_categories(&state.pool)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(feeds.into_iter().map(FeedResponse::from).collect()))
}

pub async fn get_feed(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<FeedResponse>, (StatusCode, Json<ErrorResponse>)> {
    let feed = db::get_feed_with_category(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch feed".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Feed not found".to_string(),
            }),
        ))?;
    Ok(Json(FeedResponse::from(feed)))
}

pub async fn create_feed(
    State(state): State<AppState>,
    Json(req): Json<CreateFeedRequest>,
) -> Result<(StatusCode, Json<FeedResponse>), (StatusCode, Json<ErrorResponse>)> {
    if req.feed_url.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error_message: "The feed URL is mandatory".to_string(),
            }),
        ));
    }
    // Verify category exists
    if db::get_category(&state.pool, req.category_id).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error_message: "Unable to verify category".to_string(),
            }),
        )
    })?.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Category not found".to_string(),
            }),
        ));
    }

    let feed_id = db::create_feed(&state.pool, req.feed_url.trim(), req.category_id, req.crawler)
        .await
        .map_err(|_| {
            (
                StatusCode::CONFLICT,
                Json(ErrorResponse {
                    error_message: "This feed already exists".to_string(),
                }),
            )
        })?;

    // Trigger a fetch for the new feed
    if let Some(ref trigger) = state.refresh_trigger {
        let _ = trigger.send(Some(feed_id));
    }

    let feed = db::get_feed_with_category(&state.pool, feed_id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Feed created but unable to fetch details".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error_message: "Feed created but not found".to_string(),
            }),
        ))?;

    Ok((StatusCode::CREATED, Json(FeedResponse::from(feed))))
}

pub async fn update_feed(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateFeedRequest>,
) -> Result<Json<FeedResponse>, (StatusCode, Json<ErrorResponse>)> {
    let updated = db::update_feed(
        &state.pool,
        id,
        req.title.as_deref(),
        req.feed_url.as_deref(),
        req.site_url.as_deref(),
        req.category_id,
        req.crawler,
    )
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error_message: "Unable to update feed".to_string(),
            }),
        )
    })?;
    if !updated {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Feed not found".to_string(),
            }),
        ));
    }
    let feed = db::get_feed_with_category(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch feed".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Feed not found".to_string(),
            }),
        ))?;
    Ok(Json(FeedResponse::from(feed)))
}

pub async fn delete_feed(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let deleted = db::delete_feed(&state.pool, id).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error_message: "Unable to delete feed".to_string(),
            }),
        )
    })?;
    if !deleted {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Feed not found".to_string(),
            }),
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_feed_icon(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<IconResponse>, (StatusCode, Json<ErrorResponse>)> {
    let icon = db::get_icon_by_feed_id(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch icon".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Resource not found".to_string(),
            }),
        ))?;
    Ok(Json(IconResponse::from(icon)))
}

pub async fn get_feed_entries(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(params): Query<EntryQueryParams>,
) -> Result<Json<EntriesResponse>, StatusCode> {
    let mut filter: db::EntryFilter = params.into();
    filter.feed_id = Some(id);
    let (total, entries) = db::get_entries_filtered(&state.pool, &filter)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(EntriesResponse {
        total,
        entries: entries.into_iter().map(EntryResponse::from).collect(),
    }))
}

pub async fn mark_feed_entries_as_read(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, StatusCode> {
    db::mark_all_feed_entries_read(&state.pool, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn refresh_feed(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    if !db::feed_exists(&state.pool, id).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error_message: "Unable to check feed".to_string(),
            }),
        )
    })? {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Feed not found".to_string(),
            }),
        ));
    }
    if let Some(ref trigger) = state.refresh_trigger {
        let _ = trigger.send(Some(id));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn refresh_all_feeds(State(state): State<AppState>) -> StatusCode {
    if let Some(ref trigger) = state.refresh_trigger {
        let _ = trigger.send(None); // None = refresh all
    }
    StatusCode::NO_CONTENT
}

// ---------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------

pub async fn get_entries(
    State(state): State<AppState>,
    Query(params): Query<EntryQueryParams>,
) -> Result<Json<EntriesResponse>, StatusCode> {
    let filter: db::EntryFilter = params.into();
    let (total, entries) = db::get_entries_filtered(&state.pool, &filter)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(EntriesResponse {
        total,
        entries: entries.into_iter().map(EntryResponse::from).collect(),
    }))
}

pub async fn get_entry(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<EntryResponse>, (StatusCode, Json<ErrorResponse>)> {
    let entry = db::get_entry(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch entry".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Entry not found".to_string(),
            }),
        ))?;
    Ok(Json(EntryResponse::from(entry)))
}

/// Fetch the entry's page and return the article extracted from it.
pub async fn fetch_entry_content(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(params): Query<FetchContentParams>,
) -> Result<Json<FetchContentResponse>, (StatusCode, Json<ErrorResponse>)> {
    let entry = db::get_entry(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch entry".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Entry not found".to_string(),
            }),
        ))?;

    let page = async {
        let client = extract::client()?;
        extract::fetch_content(&client, &entry.url).await
    }
    .await
    .map_err(|e| {
        warn!(entry_id = id, url = %entry.url, "content fetch failed: {e:#}");
        (
            StatusCode::BAD_GATEWAY,
            Json(ErrorResponse {
                error_message: format!("Unable to fetch the original content: {e}"),
            }),
        )
    })?;

    let content = page.content;
    if params.update_content {
        db::update_entry_content(&state.pool, id, &content)
            .await
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorResponse {
                        error_message: "Unable to update entry".to_string(),
                    }),
                )
            })?;
        // best effort, like the picture: the article is what was asked for.
        if let Err(e) = db::set_item_crawled(&state.pool, id, true).await {
            warn!(entry_id = id, "could not record the content fetch: {e:#}");
        }
        if let Some(image) = &page.image
            && let Err(e) = db::set_entry_image_if_missing(&state.pool, id, image).await
        {
            warn!(entry_id = id, "could not store the entry picture: {e:#}");
        }
    }

    Ok(Json(FetchContentResponse {
        reading_time: reading_time(&content),
        content,
    }))
}

pub async fn update_entries(
    State(state): State<AppState>,
    Json(req): Json<UpdateEntriesRequest>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    if req.status != "read" && req.status != "unread" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error_message: "Invalid status; must be 'read' or 'unread'".to_string(),
            }),
        ));
    }
    db::update_entries_status(&state.pool, &req.entry_ids, &req.status)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to update entries".to_string(),
                }),
            )
        })?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn toggle_bookmark(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    db::toggle_entry_starred(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to toggle bookmark".to_string(),
                }),
            )
        })?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Icons
// ---------------------------------------------------------------------------

pub async fn get_icon(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<IconResponse>, (StatusCode, Json<ErrorResponse>)> {
    let icon = db::get_icon_by_id(&state.pool, id)
        .await
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error_message: "Unable to fetch icon".to_string(),
                }),
            )
        })?
        .ok_or((
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error_message: "Resource not found".to_string(),
            }),
        ))?;
    Ok(Json(IconResponse::from(icon)))
}

// ---------------------------------------------------------------------------
// Counters
// ---------------------------------------------------------------------------

pub async fn get_feed_counters(
    State(state): State<AppState>,
) -> Result<Json<FeedCountersResponse>, StatusCode> {
    let (reads, unreads) = db::get_feed_counters(&state.pool)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // Miniflux keys are feed IDs as strings
    let reads: HashMap<String, i64> = reads.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let unreads: HashMap<String, i64> =
        unreads.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    Ok(Json(FeedCountersResponse { reads, unreads }))
}

// ---------------------------------------------------------------------------
// OPML Export
// ---------------------------------------------------------------------------

pub async fn export_opml(
    State(state): State<AppState>,
) -> Result<impl IntoResponse, StatusCode> {
    let feeds = db::get_feeds_for_export(&state.pool)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // Group by category
    let mut categories: std::collections::BTreeMap<String, Vec<&db::FeedExportRow>> =
        std::collections::BTreeMap::new();
    for feed in &feeds {
        categories
            .entry(feed.category_name.clone())
            .or_default()
            .push(feed);
    }

    let mut opml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<opml version="2.0">
  <head><title>slurp feeds</title></head>
  <body>
"#,
    );
    for (cat, cat_feeds) in &categories {
        opml.push_str(&format!(
            "    <outline text=\"{}\">\n",
            xml_escape(cat)
        ));
        for f in cat_feeds {
            opml.push_str(&format!(
                "      <outline type=\"rss\" text=\"{}\" xmlUrl=\"{}\" htmlUrl=\"{}\"/>\n",
                xml_escape(&f.feed_title),
                xml_escape(&f.feed_url),
                xml_escape(&f.site_url),
            ));
        }
        opml.push_str("    </outline>\n");
    }
    opml.push_str("  </body>\n</opml>\n");

    Ok((
        [(
            axum::http::header::CONTENT_TYPE,
            "application/xml; charset=utf-8",
        )],
        opml,
    ))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// ---------------------------------------------------------------------------
// Health / Version
// ---------------------------------------------------------------------------

pub async fn healthcheck() -> &'static str {
    "OK"
}

pub async fn version() -> Json<VersionResponse> {
    Json(VersionResponse::default())
}

/// Plain-text version, matching Miniflux's root `/version` endpoint.
pub async fn version_text() -> String {
    VersionResponse::default().version
}

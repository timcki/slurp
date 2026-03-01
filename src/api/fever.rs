use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::response::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use tracing::{debug, warn};

use crate::db;
use crate::pinboard;
use crate::server::AppState;

pub async fn handler(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
    body: Bytes,
) -> Json<Value> {
    debug!(?params, "fever request query params");
    debug!(body = %String::from_utf8_lossy(&body), "fever request body");

    // parse form body (may be empty for GET requests)
    let body_params: HashMap<String, String> =
        serde_urlencoded::from_bytes(&body).unwrap_or_default();

    debug!(?body_params, "fever parsed body params");

    let api_key = body_params.get("api_key").cloned().unwrap_or_default();
    let authed = api_key.eq_ignore_ascii_case(&state.api_key);

    debug!(
        api_key_provided = %api_key,
        api_key_expected = %state.api_key,
        authed,
        "fever auth check"
    );

    let now = chrono::Utc::now().timestamp();
    let mut response = json!({
        "api_version": 3,
        "auth": if authed { 1 } else { 0 },
        "last_refreshed_on_time": now,
    });

    if !authed {
        return Json(response);
    }

    let pool = &state.pool;

    if params.contains_key("groups") {
        if let Ok(groups) = db::get_groups(pool).await {
            response["groups"] = json!(groups);
        }
        if let Ok(fg) = db::get_feeds_groups(pool).await {
            response["feeds_groups"] = json!(fg);
        }
    }

    if params.contains_key("feeds") {
        if let Ok(feeds) = db::get_feeds(pool).await {
            response["feeds"] = json!(feeds);
        }
        if let Ok(fg) = db::get_feeds_groups(pool).await {
            response["feeds_groups"] = json!(fg);
        }
    }

    if params.contains_key("items") {
        let since_id = params.get("since_id").and_then(|v| v.parse().ok());
        let max_id = params.get("max_id").and_then(|v| v.parse().ok());
        let with_ids: Option<Vec<i64>> = params.get("with_ids").map(|v| {
            v.split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect()
        });

        if let Ok(items) = db::get_items(pool, since_id, max_id, with_ids.as_deref()).await {
            response["items"] = json!(items);
        }
    }

    if params.contains_key("favicons")
        && let Ok(favicons) = db::get_favicons(pool).await {
            response["favicons"] = json!(favicons);
        }

    if params.contains_key("unread_item_ids")
        && let Ok(ids) = db::get_unread_item_ids(pool).await {
            response["unread_item_ids"] = json!(ids);
        }

    if params.contains_key("saved_item_ids")
        && let Ok(ids) = db::get_saved_item_ids(pool).await {
            response["saved_item_ids"] = json!(ids);
        }

    // handle mark operations from POST body
    if let (Some(mark), Some(action), Some(id_str)) = (
        body_params.get("mark"),
        body_params.get("as"),
        body_params.get("id"),
    )
        && let Ok(id) = id_str.parse::<i64>() {
            let before: Option<i64> = body_params.get("before").and_then(|v| v.parse().ok());
            debug!(?mark, ?action, id, ?before, "fever mark operation");
            
            match (mark.as_str(), action.as_str()) {
                ("item", "read") => {
                    let _ = db::mark_item_read(pool, id).await;
                }
                ("item", "unread") => {
                    let _ = db::mark_item_unread(pool, id).await;
                }
                ("item", "saved") => {
                    let _ = db::mark_item_saved(pool, id).await;
                    if let Some(ref token) = state.pinboard_token {
                        let client = state.http_client.clone();
                        let token = token.clone();
                        let pool = pool.clone();
                        tokio::spawn(async move {
                            if let Ok(Some((url, title))) = db::get_item_url_and_title(&pool, id).await {
                                if let Err(e) = pinboard::save(&client, &token, &url, &title).await {
                                    warn!(item_id = id, error = %e, "failed to save to pinboard");
                                }
                            }
                        });
                    }
                }
                ("item", "unsaved") => {
                    let _ = db::mark_item_unsaved(pool, id).await;
                }
                ("feed", "read") => {
                    let _ = db::mark_feed_read(pool, id, before).await;
                }
                ("group", "read") => {
                    let _ = db::mark_group_read(pool, id, before).await;
                }
                _ => {}
            }
        }

    Json(response)
}

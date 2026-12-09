pub mod auth;
pub mod handlers;
pub mod types;

use axum::{
    routing::{get, put},
    Router,
};

use crate::server::AppState;

/// Build the `/v1` router (auth middleware is applied by the caller).
pub fn v1_router() -> Router<AppState> {
    Router::new()
        // User
        .route("/me", get(handlers::get_me))
        // Categories
        .route(
            "/categories",
            get(handlers::get_categories).post(handlers::create_category),
        )
        .route(
            "/categories/{id}",
            put(handlers::update_category).delete(handlers::delete_category),
        )
        .route(
            "/categories/{id}/mark-all-as-read",
            put(handlers::mark_category_entries_as_read),
        )
        .route(
            "/categories/{id}/entries",
            get(handlers::get_category_entries),
        )
        .route(
            "/categories/{id}/feeds",
            get(handlers::get_category_feeds),
        )
        // Feeds
        .route(
            "/feeds",
            get(handlers::get_feeds).post(handlers::create_feed),
        )
        .route(
            "/feeds/{id}",
            get(handlers::get_feed)
                .put(handlers::update_feed)
                .delete(handlers::delete_feed),
        )
        .route("/feeds/{id}/icon", get(handlers::get_feed_icon))
        .route("/feeds/{id}/entries", get(handlers::get_feed_entries))
        .route(
            "/feeds/{id}/mark-all-as-read",
            put(handlers::mark_feed_entries_as_read),
        )
        .route("/feeds/{id}/refresh", put(handlers::refresh_feed))
        .route("/feeds/refresh", put(handlers::refresh_all_feeds))
        .route("/feeds/counters", get(handlers::get_feed_counters))
        // Entries
        .route(
            "/entries",
            get(handlers::get_entries).put(handlers::update_entries),
        )
        .route("/entries/{id}", get(handlers::get_entry))
        .route("/entries/{id}/bookmark", put(handlers::toggle_bookmark))
        .route(
            "/entries/{id}/fetch-content",
            get(handlers::fetch_entry_content),
        )
        // Icons
        .route("/icons/{id}", get(handlers::get_icon))
        // OPML
        .route("/export", get(handlers::export_opml))
        // Version
        .route("/version", get(handlers::version))
}

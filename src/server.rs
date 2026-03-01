use axum::routing::get;
use axum::Router;
use sqlx::SqlitePool;

use crate::api;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub api_key: String,
    pub pinboard_token: Option<String>,
    pub http_client: reqwest::Client,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(api::fever::handler).post(api::fever::handler))
        .route(
            "/fever",
            get(api::fever::handler).post(api::fever::handler),
        )
        .route(
            "/fever/",
            get(api::fever::handler).post(api::fever::handler),
        )
        .with_state(state)
}

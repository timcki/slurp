use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use base64::Engine;

use crate::server::AppState;
use super::types::ErrorResponse;

/// Middleware that validates Miniflux-style authentication.
/// Accepts either:
///   - `X-Auth-Token: <api_key>`
///   - `Authorization: Basic <base64(username:api_key)>`
pub async fn auth_middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let authenticated = check_auth(request.headers(), &state.api_key);

    if !authenticated {
        return (
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error_message: "Access Unauthorized".to_string(),
            }),
        )
            .into_response();
    }

    next.run(request).await
}

fn check_auth(headers: &axum::http::HeaderMap, api_key: &str) -> bool {
    // Check X-Auth-Token header
    if let Some(token) = headers.get("X-Auth-Token") {
        if let Ok(token_str) = token.to_str() {
            if token_str == api_key {
                return true;
            }
        }
    }

    // Check Basic auth (password must match api_key)
    if let Some(auth) = headers.get("Authorization") {
        if let Ok(auth_str) = auth.to_str() {
            if let Some(encoded) = auth_str.strip_prefix("Basic ") {
                if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded) {
                    if let Ok(decoded_str) = String::from_utf8(decoded) {
                        // Format: username:password — password must match api_key
                        if let Some((_user, pass)) = decoded_str.split_once(':') {
                            if pass == api_key {
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }

    false
}

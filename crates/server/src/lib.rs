//! HomeOps server: REST API, MCP endpoint, discovery workers and the embedded web UI.

pub mod api;
pub mod auth;
pub mod db;
pub mod ingest;
pub mod inventory;
pub mod mcp;
pub mod web;

use axum::{
    Router,
    http::{HeaderName, HeaderValue, StatusCode},
};
use std::time::Duration;
use tower_http::{
    limit::RequestBodyLimitLayer, set_header::SetResponseHeaderLayer, timeout::TimeoutLayer,
    trace::TraceLayer,
};

/// The complete HTTP application: REST API, MCP endpoint and SPA, with security headers.
pub fn app(state: api::AppState, mcp_allowed_hosts: Vec<String>) -> Router {
    Router::new()
        .merge(api::router(state.clone()).layer(RequestBodyLimitLayer::new(64 * 1024)))
        .merge(mcp::router(state, mcp_allowed_hosts))
        .fallback(web::serve)
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, Duration::from_secs(30)))
        .layer(security_header("x-content-type-options", "nosniff"))
        .layer(security_header("x-frame-options", "DENY"))
        .layer(security_header("referrer-policy", "no-referrer"))
        .layer(security_header(
            "content-security-policy",
            "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; \
             connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'; object-src 'none'",
        ))
        .layer(TraceLayer::new_for_http())
}

fn security_header(name: &'static str, value: &'static str) -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::if_not_present(
        HeaderName::from_static(name),
        HeaderValue::from_static(value),
    )
}

#[cfg(test)]
mod tests;

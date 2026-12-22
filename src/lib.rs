// SPDX-License-Identifier: Apache-2.0
//! The dataset discovery service of the Health-RI catalogue: it reads CKAN and serves the discovery API of the
//! user portal.
//!
//! The binary (`main.rs`) only reads the settings and listens; the application is built here so that the tests can
//! run it without a socket.

pub mod api;
pub mod ckan;
pub mod config;
pub mod dataset;
pub mod error;
pub mod filters;
pub mod help;
pub mod help_source;
pub mod lenient;
pub mod merge;
pub mod model;
pub mod observability;
pub mod search;

use std::sync::Arc;

use axum::http::{header, HeaderValue, Method};
use axum::Router;
use tower_http::cors::{AllowOrigin, CorsLayer};

/// The service: the routes of the API, with CORS for the origins of the settings and a log line per request
/// (see [`observability`]).
pub fn app(config: config::Config) -> Result<Router, Box<dyn std::error::Error>> {
    app_with(config, observability::Observability::from_env())
}

/// [`app`] with the settings of the access log given instead of read from the environment.
pub fn app_with(
    config: config::Config,
    observability: observability::Observability,
) -> Result<Router, Box<dyn std::error::Error>> {
    let ckan = ckan::Ckan::new(&config.ckan_url, config.ckan_timeout)?;

    // a browser sends the origin without a closing slash, so `https://example.org/` in the settings must still match
    let origins: Vec<HeaderValue> =
        config.cors_origins.iter().filter_map(|o| o.trim_end_matches('/').parse().ok()).collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([Method::POST, Method::OPTIONS, Method::GET])
        .allow_headers([
            header::ACCEPT,
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            "x-requested-with".parse()?,
            // a browser that traces its calls sends these; without them the preflight refuses the call
            "traceparent".parse()?,
            "tracestate".parse()?,
            "x-request-id".parse()?,
        ])
        .expose_headers(["x-request-id".parse()?]);

    let state = api::AppState { ckan, config: Arc::new(config), help_loader: help_source::HelpLoader::new()? };
    Ok(api::router(state)
        .layer(cors)
        .layer(axum::middleware::from_fn_with_state(observability, observability::access_log)))
}

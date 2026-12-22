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
pub mod search;

use std::sync::Arc;

use axum::http::{header, HeaderValue, Method};
use axum::Router;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

/// The service: the routes of the API, with CORS for the origins of the settings and a log line per request.
pub fn app(config: config::Config) -> Result<Router, Box<dyn std::error::Error>> {
    let ckan = ckan::Ckan::new(&config.ckan_url, config.ckan_timeout)?;

    let origins: Vec<HeaderValue> = config.cors_origins.iter().filter_map(|o| o.parse().ok()).collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([Method::POST, Method::OPTIONS, Method::GET])
        .allow_headers([header::ACCEPT, header::AUTHORIZATION, header::CONTENT_TYPE, "x-requested-with".parse()?]);

    let state = api::AppState { ckan, config: Arc::new(config), help_loader: help_source::HelpLoader::new()? };
    Ok(api::router(state).layer(cors).layer(TraceLayer::new_for_http()))
}

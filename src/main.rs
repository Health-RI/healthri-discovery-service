// SPDX-License-Identifier: Apache-2.0
//! The dataset discovery service of the Health-RI catalogue: it reads CKAN and serves the discovery API of the
//! user portal.

mod api;
mod ckan;
mod config;
mod dataset;
mod error;
mod filters;
mod help;
mod lenient;
mod model;
mod search;

use std::sync::Arc;

use axum::http::{header, HeaderValue, Method};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let config = config::Config::from_env();
    let ckan = ckan::Ckan::new(&config.ckan_url, config.ckan_timeout)?;

    let origins: Vec<HeaderValue> = config.cors_origins.iter().filter_map(|o| o.parse().ok()).collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([Method::POST, Method::OPTIONS, Method::GET])
        .allow_headers([header::ACCEPT, header::AUTHORIZATION, header::CONTENT_TYPE, "x-requested-with".parse()?]);

    let port = config.port;
    let state = api::AppState { ckan, config: Arc::new(config) };
    let app = api::router(state).layer(cors).layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!("healthri-discovery-service listening on port {port}");
    axum::serve(listener, app).with_graceful_shutdown(shutdown()).await?;
    Ok(())
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}

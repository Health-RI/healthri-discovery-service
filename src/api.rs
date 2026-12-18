// SPDX-License-Identifier: Apache-2.0
//! The HTTP layer: the routes of the discovery API and what each of them asks CKAN.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::Value;

use crate::ckan::Ckan;
use crate::config::Config;
use crate::dataset;
use crate::error::ApiError;
use crate::help;
use crate::lenient::{get as member, text};
use crate::model::RetrievedDataset;

#[derive(Clone)]
pub struct AppState {
    pub ckan: Ckan,
    pub config: Arc<Config>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        // `{id}.{format}` and `{id}` share a route: a dot in the segment names a serialization
        .route("/api/v1/datasets/{id_and_format}", get(retrieve_dataset_or_export))
        .with_state(state)
}

/// The language the client prefers: the first of `Accept-Language` (by weight), in lower case, else the default.
pub fn preferred_language(headers: &HeaderMap, config: &Config) -> Option<String> {
    let header = headers.get(header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok());
    if let Some(header) = header {
        let mut tags: Vec<(f32, usize, &str)> = header
            .split(',')
            .enumerate()
            .filter_map(|(position, entry)| {
                let mut parts = entry.split(';');
                let tag = parts.next()?.trim();
                if tag.is_empty() {
                    return None;
                }
                let weight = parts
                    .find_map(|p| p.trim().strip_prefix("q=").and_then(|q| q.parse::<f32>().ok()))
                    .unwrap_or(1.0);
                Some((weight, position, tag))
            })
            .collect();
        tags.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        if let Some((_, _, tag)) = tags.first() {
            return Some(tag.to_lowercase());
        }
    }
    config.default_language.clone()
}

async fn retrieve_dataset_or_export(
    State(state): State<AppState>,
    Path(id_and_format): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    match id_and_format.split_once('.') {
        Some((id, format)) => export_dataset(&state, id, format, &headers).await,
        None => {
            let language = preferred_language(&headers, &state.config);
            let dataset = retrieve_dataset(&state, &id_and_format, language.as_deref()).await?;
            Ok(Json(dataset).into_response())
        }
    }
}

/// A dataset as CKAN serializes it, handed on as it is.
async fn export_dataset(state: &AppState, id: &str, format: &str, headers: &HeaderMap) -> Result<Response, ApiError> {
    let content_type = match format {
        "jsonld" => "application/ld+json",
        "rdf" => "application/rdf+xml",
        "ttl" => "text/turtle",
        other => return Err(ApiError::BadRequest(format!("Unsupported format: {other}"))),
    };
    let authorization = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    let body = state
        .ckan
        .export(id, format, authorization)
        .await?
        .ok_or_else(|| ApiError::DatasetNotFound(id.to_string()))?;
    let disposition = format!("attachment; filename=\"{id}.{format}\"");
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

pub async fn retrieve_dataset(state: &AppState, id: &str, language: Option<&str>) -> Result<RetrievedDataset, ApiError> {
    let package = state
        .ckan
        .package_show(id, language)
        .await?
        .ok_or_else(|| ApiError::DatasetNotFound(id.to_string()))?;

    let mut mapped = dataset::retrieved_dataset(&package);

    let dataset_type = type_name(&package);
    let references = dataset::series_references(&package);
    let help_texts = help::dataset_help_texts(&state.ckan, language, &dataset_type, !references.is_empty()).await;
    if !help_texts.is_empty() {
        mapped.help_text = Some(help_texts);
    }

    let mut series = Vec::with_capacity(references.len());
    for reference in &references {
        series.push(resolve_series(state, reference, language).await);
    }
    mapped.in_series = series;
    Ok(mapped)
}

/// The scheming type of a package: its type, else `dataset`.
fn type_name(package: &Value) -> String {
    let name = match member(package, "type") {
        Some(Value::Object(map)) => ["name", "display_name"]
            .iter()
            .find_map(|key| map.get(*key).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
            .map(|s| s.trim().to_string()),
        other => text(other).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
    };
    name.unwrap_or_else(|| "dataset".to_string())
}

/// A series the dataset is in. The answer stays whole when CKAN cannot show a series: the reference stands for it.
async fn resolve_series(state: &AppState, reference: &str, language: Option<&str>) -> crate::model::DatasetSeries {
    match state.ckan.package_show(reference, language).await {
        Ok(Some(package)) => dataset::dataset_series(&package),
        Ok(None) => dataset::fallback_series(reference),
        Err(error) => {
            tracing::warn!("Could not retrieve the series {reference}: {error}");
            dataset::fallback_series(reference)
        }
    }
}

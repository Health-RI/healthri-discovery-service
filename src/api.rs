// SPDX-License-Identifier: Apache-2.0
//! The HTTP layer: the routes of the discovery API and what each of them asks CKAN.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};

use crate::ckan::Ckan;
use crate::config::Config;
use crate::dataset;
use crate::error::ApiError;
use crate::help;
use crate::lenient::{get as member, text};
use crate::merge;
use crate::model::{DatasetSearchQuery, DatasetsSearchResponse, Filter, RetrievedDataset, ValueLabel};
use crate::search;

/// The most a search request may weigh. A search is a text, some filters and a page; 1 MiB is far more than
/// any of those needs and bounds what is parsed.
pub const MAX_SEARCH_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub ckan: Ckan,
    pub config: Arc<Config>,
    pub help_loader: crate::help_source::HelpLoader,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        // `{id}.{format}` and `{id}` share a route: a dot in the segment names a serialization
        .route("/health", get(health))
        .route("/api/v1/datasets/search", post(search_datasets).layer(DefaultBodyLimit::max(MAX_SEARCH_BYTES)))
        .route("/api/v1/datasets/{id_and_format}", get(retrieve_dataset_or_export))
        .route("/api/v1/filters", get(retrieve_filters))
        .route("/api/v1/filters/{key}/values", get(retrieve_filter_values))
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
                let weight =
                    parts.find_map(|p| p.trim().strip_prefix("q=").and_then(|q| q.parse::<f32>().ok())).unwrap_or(1.0);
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
    let body =
        state.ckan.export(id, format, authorization).await?.ok_or_else(|| ApiError::DatasetNotFound(id.to_string()))?;
    let disposition = format!("attachment; filename=\"{id}.{format}\"");
    let mut response = (StatusCode::OK, body).into_response();
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

pub async fn retrieve_dataset(
    state: &AppState,
    id: &str,
    language: Option<&str>,
) -> Result<RetrievedDataset, ApiError> {
    let package =
        state.ckan.package_show(id, language).await?.ok_or_else(|| ApiError::DatasetNotFound(id.to_string()))?;

    let mut mapped = dataset::retrieved_dataset(&package);

    let dataset_type = type_name(&package);
    let references = dataset::series_references(&package);
    let help_texts = match state.config.help_texts.dataset.as_deref() {
        Some(source) => {
            let ttl = state.config.help_texts.cache_ttl;
            let mut texts = std::collections::BTreeMap::new();
            for key in help::property_keys() {
                if let Some(text) = state.help_loader.lookup(source, ttl, key, language).await {
                    texts.insert(key.to_string(), text);
                }
            }
            texts
        }
        None => help::dataset_help_texts(&state.ckan, language, &dataset_type, !references.is_empty()).await,
    };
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

/// `POST /api/v1/datasets/search`
async fn search_datasets(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Result<Response, ApiError> {
    let query = parse_query(&body)?;
    let language = preferred_language(&headers, &state.config);
    // the access log gets the length and a hash of the free text, never the text
    let logged = crate::observability::SearchLog::of(query.query.as_deref());
    let mut response = match search_datasets_in_ckan(&state, &query, language.as_deref()).await {
        Ok(result) => Json(result).into_response(),
        Err(error) => error.into_response(),
    };
    response.extensions_mut().insert(logged);
    Ok(response)
}

/// The query of the body. A `null` is as good as a missing member, as the clients of this API expect.
fn parse_query(body: &[u8]) -> Result<DatasetSearchQuery, ApiError> {
    if body.len() > MAX_SEARCH_BYTES {
        return Err(ApiError::BadRequest(format!("The search is larger than {MAX_SEARCH_BYTES} bytes")));
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(DatasetSearchQuery::default());
    }
    let value: Value =
        serde_json::from_slice(body).map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    serde_json::from_value(without_nulls(value))
        .map_err(|error| ApiError::BadRequest(format!("Invalid query: {error}")))
}

fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, without_nulls(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(without_nulls).collect()),
        other => other,
    }
}

pub async fn search_datasets_in_ckan(
    state: &AppState,
    query: &DatasetSearchQuery,
    language: Option<&str>,
) -> Result<DatasetsSearchResponse, ApiError> {
    let (temporal_min, temporal_max) = search::temporal_coverage_bounds(query)?;
    let settings = &state.config.datasets;

    let mut request = Map::new();
    if let Some(text) = query.query.as_deref() {
        request.insert("q".into(), json!(search::free_text_query(text, state.config.phrase_fields.as_deref())));
        if !text.trim().is_empty() {
            request.insert("defType".into(), json!(search::TEXT_QUERY_PARSER));
            if let Some(fields) = state.config.query_fields.as_deref() {
                request.insert("qf".into(), json!(fields));
            }
        }
    }
    request.insert("fq".into(), json!(search::facet_query(query)));
    request.insert(
        "sort".into(),
        json!(search::normalize_sort(query.sort.as_deref().unwrap_or("score desc, metadata_modified desc"))),
    );
    request.insert("rows".into(), json!(query.rows.unwrap_or(10)));
    request.insert("start".into(), json!(query.start.unwrap_or(0)));
    request.insert("facet.field".into(), json!(settings.selected_facet_field()));
    request.insert("facet.limit".into(), json!(-1));
    if let Some(min) = temporal_min {
        request.insert("ext_temporal_min".into(), json!(min));
    }
    if let Some(max) = temporal_max {
        request.insert("ext_temporal_max".into(), json!(max));
    }
    settings.apply_stats(&mut request);
    let request = Value::Object(request);

    let result = state.ckan.package_search(language, &request).await?;
    let results: Vec<_> = member(&result, "results")
        .and_then(Value::as_array)
        .map(|packages| packages.iter().map(dataset::searched_dataset).collect())
        .unwrap_or_default();
    let count = crate::lenient::integer(member(&result, "count")).unwrap_or(results.len() as i64);
    let mut facets = settings.map(&result);
    enrich_filters(state, language, &mut facets).await;
    merge_equal_labels(state, language, &request, &mut facets).await;
    Ok(DatasetsSearchResponse { count: Some(count), results, facets, beacon_error: None })
}

/// `GET /api/v1/filters`: the filters on offer, with their groups.
async fn retrieve_filters(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Vec<Filter>>, ApiError> {
    let language = preferred_language(&headers, &state.config);
    let settings = &state.config.datasets;
    let mut request = Map::new();
    request.insert("rows".into(), json!(0));
    request.insert("start".into(), json!(0));
    request.insert("facet.limit".into(), json!(-1));
    request.insert("facet.field".into(), json!(settings.selected_facet_field()));
    settings.apply_stats(&mut request);
    let request = Value::Object(request);

    let result = state.ckan.package_search(language.as_deref(), &request).await?;
    let mut filters = settings.map(&result);
    enrich_filters(&state, language.as_deref(), &mut filters).await;
    merge_equal_labels(&state, language.as_deref(), &request, &mut filters).await;
    for filter in &mut filters {
        filter.group = Some(settings.group_of(filter.key.as_deref().unwrap_or_default()));
    }
    Ok(Json(filters))
}

/// `GET /api/v1/filters/{key}/values`: every value a facet has, with its count.
async fn retrieve_filter_values(
    State(state): State<AppState>,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<ValueLabel>>, ApiError> {
    let language = preferred_language(&headers, &state.config);
    let request = json!({
        "facet.field": serde_json::to_string(&[&key]).unwrap_or_default(),
        "rows": 0,
        "facet.limit": -1,
    });
    let result = state.ckan.package_search(language.as_deref(), &request).await?;
    let values = member(&result, "search_facets")
        .and_then(|facets| member(facets, &key))
        .map(crate::filters::items_of)
        .unwrap_or_default();
    let mut filters =
        vec![Filter { key: Some(key), r#type: Some("DROPDOWN".into()), values: Some(values), ..Default::default() }];
    merge_equal_labels(&state, language.as_deref(), &request, &mut filters).await;
    Ok(Json(filters.remove(0).values.unwrap_or_default()))
}

/// The help texts of the filters: from the YAML file when one is set, else from CKAN.
async fn enrich_filters(state: &AppState, language: Option<&str>, filters: &mut [Filter]) {
    let sources = &state.config.help_texts;
    let Some(source) = sources.filters.as_deref() else {
        return state.config.datasets.enrich(&state.ckan, language, filters).await;
    };
    for filter in filters.iter_mut() {
        let Some(key) = filter.key.as_deref().filter(|key| !key.trim().is_empty()) else { continue };
        if let Some(text) = state.help_loader.lookup(source, sources.cache_ttl, key, language).await {
            filter.help_text = Some(text);
        }
    }
}

/// Offers the values of a filter that carry the same label as one value, counted over the search that was asked.
async fn merge_equal_labels(state: &AppState, language: Option<&str>, request: &Value, filters: &mut [Filter]) {
    let merged = merge::merge_equal_labels(filters);
    if let Some(request) = request.as_object() {
        merge::exact_counts(&state.ckan, language, request, filters, &merged).await;
    }
}

/// `GET /health`: the service is up. It does not ask CKAN, so that a slow CKAN does not get the service restarted.
async fn health() -> Json<Value> {
    Json(json!({"status": "UP"}))
}

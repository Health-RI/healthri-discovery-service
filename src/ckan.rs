// SPDX-License-Identifier: Apache-2.0
//! The calls to CKAN. The service reads CKAN through its action API only; it never touches its database or Solr.
//!
//! Responses are kept as JSON values: the shape of a field depends on the metadata profile of the deployment,
//! and the mapping reads it tolerantly (see `lenient`).

use std::time::Duration;

use reqwest::header::{ACCEPT_LANGUAGE, AUTHORIZATION};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde_json::Value;

use crate::error::ApiError;

#[derive(Clone)]
pub struct Ckan {
    client: Client,
    base_url: String,
}

impl Ckan {
    pub fn new(base_url: &str, timeout: Duration) -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(timeout).build()?;
        Ok(Self { client, base_url: base_url.trim_end_matches('/').to_string() })
    }

    fn action(&self, name: &str) -> String {
        format!("{}/api/3/action/{}", self.base_url, name)
    }

    /// `enhanced_package_show`: a package with its translatable values in the language of the request.
    /// `None` when CKAN does not know the package.
    pub async fn package_show(&self, id: &str, language: Option<&str>) -> Result<Option<Value>, ApiError> {
        let mut request = self.client.get(self.action("enhanced_package_show")).query(&[("id", id)]);
        if let Some(language) = language {
            request = request.header(ACCEPT_LANGUAGE, language);
        }
        let response = timed_send(request).await.map_err(upstream)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        result_of(response).await
    }

    /// `enhanced_package_search`: the `result` of the answer (`count`, `results`, `search_facets`, `stats`).
    pub async fn package_search(&self, language: Option<&str>, request: &Value) -> Result<Value, ApiError> {
        let mut call = self.client.post(self.action("enhanced_package_search")).json(request);
        if let Some(language) = language {
            call = call.header(ACCEPT_LANGUAGE, language);
        }
        let response = timed_send(call).await.map_err(upstream)?;
        result_of(response).await?.ok_or_else(|| ApiError::Upstream("CKAN returned no result".into()))
    }

    /// The help texts of the fields of a dataset type, keyed by the name of the schema field.
    pub async fn dataset_help_texts(
        &self,
        language: Option<&str>,
        dataset_type: &str,
        keys: &[&str],
    ) -> Result<Value, ApiError> {
        let keys = serde_json::to_string(keys).unwrap_or_else(|_| "[]".into());
        let mut call = self
            .client
            .get(self.action("gdi_dataset_help_texts_show"))
            .query(&[("type", dataset_type), ("keys", keys.as_str())]);
        if let Some(language) = language {
            call = call.header(ACCEPT_LANGUAGE, language);
        }
        let response = timed_send(call).await.map_err(upstream)?;
        Ok(result_of(response).await?.unwrap_or(Value::Null))
    }

    /// The help texts of the filters, keyed by filter key.
    pub async fn filter_help_texts(&self, language: Option<&str>, keys: &[String]) -> Result<Value, ApiError> {
        let keys = serde_json::to_string(keys).unwrap_or_else(|_| "[]".into());
        let mut call = self.client.get(self.action("gdi_filter_help_texts_show")).query(&[("keys", keys.as_str())]);
        if let Some(language) = language {
            call = call.header(ACCEPT_LANGUAGE, language);
        }
        let response = timed_send(call).await.map_err(upstream)?;
        Ok(result_of(response).await?.unwrap_or(Value::Null))
    }

    /// A dataset in a serialization CKAN offers (`jsonld`, `rdf`, `ttl`). `None` when CKAN does not know it.
    pub async fn export(
        &self,
        id: &str,
        format: &str,
        authorization: Option<&str>,
    ) -> Result<Option<String>, ApiError> {
        let mut call = self.client.get(format!("{}/dataset/{}.{}", self.base_url, id, format));
        if let Some(authorization) = authorization {
            call = call.header(AUTHORIZATION, authorization);
        }
        let response = timed_send(call).await.map_err(upstream)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let response = response.error_for_status().map_err(upstream)?;
        Ok(Some(response.text().await.map_err(upstream)?))
    }
}

/// The headers that tie a call to the request of the client that caused it: `X-Request-Id` and `traceparent`.
fn correlated(mut call: RequestBuilder) -> RequestBuilder {
    for (name, value) in crate::observability::outgoing_headers() {
        call = call.header(name, value);
    }
    call
}

/// Sends a call to CKAN with the headers of the request, and counts it for the access log.
async fn timed_send(call: RequestBuilder) -> Result<Response, reqwest::Error> {
    let started = std::time::Instant::now();
    let answer = correlated(call).send().await;
    crate::observability::record_ckan_call(started.elapsed());
    answer
}

fn upstream(error: reqwest::Error) -> ApiError {
    ApiError::Upstream(error.to_string())
}

/// The `result` of a CKAN action answer. A non-success status is an error of CKAN, not of the caller.
async fn result_of(response: Response) -> Result<Option<Value>, ApiError> {
    let status = response.status();
    let body: Value = response.json().await.map_err(upstream)?;
    if !status.is_success() {
        let message = body
            .pointer("/error/message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("CKAN answered {status}"));
        return Err(ApiError::Upstream(message));
    }
    Ok(body.get("result").filter(|result| !result.is_null()).cloned())
}

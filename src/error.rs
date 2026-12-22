// SPDX-License-Identifier: Apache-2.0
//! The errors of the API and how they are answered: the same titles and statuses as the discovery service
//! this one replaces, so that a client sees no difference.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::model::ErrorResponse;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Dataset {0} not found")]
    DatasetNotFound(String),
    #[error("{0}")]
    InvalidFacet(String),
    #[error("{0}")]
    BadRequest(String),
    /// CKAN did not answer, or answered with an error.
    #[error("{0}")]
    Upstream(String),
}

impl ApiError {
    fn parts(&self) -> (StatusCode, &'static str) {
        match self {
            ApiError::DatasetNotFound(_) => (StatusCode::NOT_FOUND, "Dataset Not Found"),
            ApiError::InvalidFacet(_) => (StatusCode::BAD_REQUEST, "Invalid Facet"),
            ApiError::BadRequest(_) => (StatusCode::BAD_REQUEST, "Not expected argument"),
            ApiError::Upstream(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Not expected exception"),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, title) = self.parts();
        let body = ErrorResponse {
            title: Some(title.to_string()),
            status: Some(i64::from(status.as_u16())),
            detail: Some(self.to_string()),
        };
        let mut response = (status, Json(body)).into_response();
        // the access log line of the request tells what went wrong; there is no second line
        response.extensions_mut().insert(crate::observability::ErrorLog::of(&self.to_string()));
        response
    }
}

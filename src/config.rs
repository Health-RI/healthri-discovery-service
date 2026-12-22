// SPDX-License-Identifier: Apache-2.0
//! The settings of the service, from the environment.
//!
//! | variable | default | meaning |
//! |---|---|---|
//! | `CKAN_URL` | `http://localhost:5000` | base URL of CKAN |
//! | `PORT` | `8080` | port to listen on |
//! | `DEFAULT_ACCEPT_LANGUAGE` | `en-GB` | language used when a request names none |
//! | `CORS_ORIGINS` | `http://localhost:3000` | allowed origins, comma separated |
//! | `CKAN_TIMEOUT_SECONDS` | `30` | timeout of a call to CKAN |
//! | `SEARCH_QUERY_FIELDS` | the weights of the model, see [`crate::search::DEFAULT_QUERY_FIELDS`] | fields and weights of the free text (`field^weight` separated by spaces); `ckan` leaves them to CKAN |
//! | `SEARCH_PHRASE_FIELDS` | twice the weights of the title, keywords, description and the terms, see [`crate::search::DEFAULT_PHRASE_FIELDS`] | fields and weights of the phrase boost; `none` turns it off |
//! | `HELPTEXT_FILTERS_SOURCE` | not set: CKAN | YAML file (path or URL) with the help texts of the filters, see [`crate::help_source`] |
//! | `HELPTEXT_DATASET_SOURCE` | not set: CKAN | YAML file (path or URL) with the help texts of the properties of a dataset |
//! | `HELPTEXT_CACHE_TTL_SECONDS` | `300` | how long a YAML file is used before it is read again |
//!
//! The filters on offer are set with the `DATASETS_*` variables, see [`DatasetSettings`].

use std::env;
use std::time::Duration;

use crate::filters::DatasetSettings;
use crate::help_source::HelpTextSources;

#[derive(Debug, Clone)]
pub struct Config {
    pub ckan_url: String,
    pub port: u16,
    pub default_language: Option<String>,
    pub cors_origins: Vec<String>,
    pub ckan_timeout: Duration,
    /// The `qf` of the free text search; `None` leaves the fields and weights to CKAN.
    pub query_fields: Option<String>,
    /// The fields a phrase of the free text is boosted in, with weights; `None` turns the boost off.
    pub phrase_fields: Option<String>,
    /// Where the help texts come from: CKAN, or a YAML file per endpoint.
    pub help_texts: HelpTextSources,
    pub datasets: DatasetSettings,
}

fn variable(name: &str) -> Option<String> {
    env::var(name).ok().map(|v| v.trim().to_string())
}

impl Config {
    pub fn from_env() -> Self {
        let default_language = match variable("DEFAULT_ACCEPT_LANGUAGE") {
            Some(language) => Some(language).filter(|l| !l.is_empty()),
            None => Some("en-GB".to_string()),
        };
        Self {
            ckan_url: variable("CKAN_URL").filter(|v| !v.is_empty()).unwrap_or_else(|| "http://localhost:5000".into()),
            port: variable("PORT").and_then(|p| p.parse().ok()).unwrap_or(8080),
            default_language,
            cors_origins: variable("CORS_ORIGINS")
                .unwrap_or_else(|| "http://localhost:3000".into())
                .split(',')
                .map(|origin| origin.trim().to_string())
                .filter(|origin| !origin.is_empty())
                .collect(),
            ckan_timeout: Duration::from_secs(
                variable("CKAN_TIMEOUT_SECONDS").and_then(|s| s.parse().ok()).unwrap_or(30),
            ),
            query_fields: crate::search::query_fields(variable("SEARCH_QUERY_FIELDS").as_deref()),
            phrase_fields: crate::search::phrase_fields(variable("SEARCH_PHRASE_FIELDS").as_deref()),
            help_texts: HelpTextSources {
                filters: variable("HELPTEXT_FILTERS_SOURCE").filter(|v| !v.is_empty()),
                dataset: variable("HELPTEXT_DATASET_SOURCE").filter(|v| !v.is_empty()),
                cache_ttl: Duration::from_secs(
                    variable("HELPTEXT_CACHE_TTL_SECONDS").and_then(|s| s.parse().ok()).unwrap_or(300),
                ),
            },
            datasets: DatasetSettings::from_env(),
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
//! Help texts from a YAML file instead of CKAN: a local file or an http(s) URL, per endpoint.
//!
//! The file is an editable copy of what the information icons next to the filters and the properties of a dataset
//! say, so the texts (and links) change without a release. It is the format of the `catalogue-information-boxes`
//! repository:
//!
//! ```yaml
//! access_rights:            # a filter key, or a property of the dataset in the API
//!   text: {en: "...", nl: "..."}
//!   link:                   # optional
//!     label: {en: ["More info"], nl: ["Meer info"]}   # per language, a text or a list of texts
//!     value: ["https://example.org/access-rights"]    # a list of URLs, the same in every language
//! ```
//!
//! The text is the one of the language of the request (the part of the tag before the `-`), else English. If the
//! labels and the URLs of a link are not the same number, the shorter list is filled up with `More info` and `#`.
//!
//! A file is read again when it is older than the cache time. If reading fails, the last good copy stays in use (and
//! is tried again after the cache time); with no copy there are no help texts from it, and the filters and
//! properties go without.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_yaml_ng::Value;

use crate::model::{HelpText, HelpTextLink};

const DEFAULT_LANGUAGE: &str = "en";
const DUMMY_LABEL: &str = "More info";
const DUMMY_VALUE: &str = "#";

/// Where the help texts come from, per endpoint. `None`: from CKAN, as without this setting.
#[derive(Debug, Clone)]
pub struct HelpTextSources {
    /// The YAML file (path or URL) for the filters.
    pub filters: Option<String>,
    /// The YAML file (path or URL) for the properties of a dataset.
    pub dataset: Option<String>,
    /// How long a file is used before it is read again.
    pub cache_ttl: Duration,
}

impl Default for HelpTextSources {
    fn default() -> Self {
        Self { filters: None, dataset: None, cache_ttl: Duration::from_secs(300) }
    }
}

#[derive(Debug, Deserialize)]
struct Entry {
    text: Option<HashMap<String, String>>,
    link: Option<LinkEntry>,
}

#[derive(Debug, Deserialize)]
struct LinkEntry {
    label: Option<HashMap<String, OneOrMany>>,
    value: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

struct Cached {
    fetched: Instant,
    entries: Arc<HashMap<String, Entry>>,
    ok: bool,
}

/// Reads and caches the YAML files. Cheap to clone: the copies share the cache.
#[derive(Clone)]
pub struct HelpLoader {
    client: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, Cached>>>,
}

impl HelpLoader {
    pub fn new() -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self { client, cache: Arc::default() })
    }

    /// The help text of `key` in the file at `location`, in the language of the request.
    pub async fn lookup(&self, location: &str, ttl: Duration, key: &str, language: Option<&str>) -> Option<HelpText> {
        let entries = self.entries(location, ttl).await;
        entries.get(key).map(|entry| resolve(entry, &normalize_language(language)))
    }

    async fn entries(&self, location: &str, ttl: Duration) -> Arc<HashMap<String, Entry>> {
        if location.trim().is_empty() {
            return Arc::default();
        }
        if let Some(cached) = self.cache.lock().ok().and_then(|cache| {
            cache.get(location).filter(|cached| cached.fetched.elapsed() < ttl).map(|cached| cached.entries.clone())
        }) {
            return cached;
        }
        let read = self.read(location).await;
        let Ok(mut cache) = self.cache.lock() else { return Arc::default() };
        match read {
            Ok(entries) => {
                let entries = Arc::new(entries);
                cache.insert(
                    location.to_string(),
                    Cached { fetched: Instant::now(), entries: entries.clone(), ok: true },
                );
                entries
            }
            Err(error) => {
                tracing::warn!("Could not read the help text source {location}: {error}");
                // The last good copy stays; the failure is not retried before the cache time is over
                let previous = cache.get(location).filter(|cached| cached.ok).map(|cached| cached.entries.clone());
                let entries = previous.clone().unwrap_or_default();
                cache.insert(
                    location.to_string(),
                    Cached { fetched: Instant::now(), entries: entries.clone(), ok: previous.is_some() },
                );
                entries
            }
        }
    }

    async fn read(&self, location: &str) -> Result<HashMap<String, Entry>, String> {
        let content = if location.starts_with("http://") || location.starts_with("https://") {
            let response = self.client.get(location).send().await.map_err(|e| e.to_string())?;
            if !response.status().is_success() {
                return Err(format!("status {}", response.status()));
            }
            response.text().await.map_err(|e| e.to_string())?
        } else {
            tokio::fs::read_to_string(location).await.map_err(|e| e.to_string())?
        };
        parse(&content)
    }
}

/// The entries of a file. One entry in a shape that is not known is left out (and logged), not the whole file.
fn parse(content: &str) -> Result<HashMap<String, Entry>, String> {
    let document: Value = serde_yaml_ng::from_str(content).map_err(|e| e.to_string())?;
    let mapping = match document {
        Value::Mapping(mapping) => mapping,
        Value::Null => return Ok(HashMap::new()),
        _ => return Err("not a mapping of keys to help texts".into()),
    };
    let mut entries = HashMap::new();
    for (key, value) in mapping {
        let Some(key) = key.as_str().map(String::from) else { continue };
        match serde_yaml_ng::from_value::<Entry>(value) {
            Ok(entry) => {
                entries.insert(key, entry);
            }
            Err(error) => tracing::warn!("The help text of {key} is not readable and is left out: {error}"),
        }
    }
    Ok(entries)
}

/// `nl-NL` and `NL` are `nl`; nothing is `en`.
fn normalize_language(language: Option<&str>) -> String {
    let language = language.map(str::trim).filter(|l| !l.is_empty()).unwrap_or(DEFAULT_LANGUAGE).to_lowercase();
    match language.split_once('-') {
        Some((main, _)) if !main.is_empty() => main.to_string(),
        _ => language,
    }
}

fn resolve(entry: &Entry, language: &str) -> HelpText {
    let text =
        entry.text.as_ref().and_then(|texts| texts.get(language).or_else(|| texts.get(DEFAULT_LANGUAGE))).cloned();
    let (mut labels, mut values) = match &entry.link {
        Some(link) => (
            link.label
                .as_ref()
                .and_then(|labels| labels.get(language).or_else(|| labels.get(DEFAULT_LANGUAGE)))
                .map(|label| match label {
                    OneOrMany::One(label) => vec![label.clone()],
                    OneOrMany::Many(labels) => labels.clone(),
                })
                .unwrap_or_default(),
            link.value.clone().unwrap_or_default(),
        ),
        None => (Vec::new(), Vec::new()),
    };
    let size = labels.len().max(values.len());
    labels.resize(size, DUMMY_LABEL.to_string());
    values.resize(size, DUMMY_VALUE.to_string());
    HelpText { text, link: Some(HelpTextLink { label: Some(labels), value: Some(values) }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
access_rights:
  text:
    en: "Who may use the data."
    nl: "Wie de data mag gebruiken."
  link:
    label:
      en: ["More info", "Even more"]
      nl: "Meer info"
    value: ["https://example.org/a"]
title:
  text:
    en: "The title."
broken:
  text: 12
"#;

    fn entries() -> HashMap<String, Entry> {
        parse(FILE).unwrap()
    }

    #[test]
    fn the_language_of_the_request_picks_the_text_and_the_label() {
        let entries = entries();
        let dutch = resolve(&entries["access_rights"], &normalize_language(Some("nl-NL")));
        assert_eq!(dutch.text.as_deref(), Some("Wie de data mag gebruiken."));
        let link = dutch.link.unwrap();
        // one label, one URL
        assert_eq!(link.label, Some(vec!["Meer info".to_string()]));
        assert_eq!(link.value, Some(vec!["https://example.org/a".to_string()]));
    }

    #[test]
    fn an_unknown_language_falls_back_to_english_and_the_shorter_list_is_filled_up() {
        let entries = entries();
        let english = resolve(&entries["access_rights"], &normalize_language(Some("fr")));
        assert_eq!(english.text.as_deref(), Some("Who may use the data."));
        let link = english.link.unwrap();
        assert_eq!(link.label, Some(vec!["More info".to_string(), "Even more".to_string()]));
        assert_eq!(link.value, Some(vec!["https://example.org/a".to_string(), "#".to_string()]));
    }

    #[test]
    fn an_entry_without_a_link_has_an_empty_link() {
        let entries = entries();
        let title = resolve(&entries["title"], "en");
        assert_eq!(title.link, Some(HelpTextLink { label: Some(vec![]), value: Some(vec![]) }));
    }

    #[test]
    fn one_unreadable_entry_does_not_take_the_file_down() {
        let entries = entries();
        assert!(entries.contains_key("title") && !entries.contains_key("broken"));
        assert!(parse("- a list\n- is no file").is_err());
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn languages_are_read_without_region_and_case() {
        assert_eq!(normalize_language(Some("NL-nl")), "nl");
        assert_eq!(normalize_language(Some("en")), "en");
        assert_eq!(normalize_language(None), "en");
        assert_eq!(normalize_language(Some("  ")), "en");
    }

    #[tokio::test]
    async fn a_file_is_read_once_per_cache_time_and_the_last_good_copy_survives_a_failure() {
        let path = std::env::temp_dir().join(format!("help-source-{}.yaml", std::process::id()));
        std::fs::write(&path, "a:\n  text: {en: first}\n").unwrap();
        let location = path.to_str().unwrap().to_string();
        let loader = HelpLoader::new().unwrap();
        let ttl = Duration::from_millis(150);

        let text = |loader: &HelpLoader| {
            let (loader, location) = (loader.clone(), location.clone());
            async move { loader.lookup(&location, ttl, "a", None).await.and_then(|h| h.text) }
        };
        assert_eq!(text(&loader).await.as_deref(), Some("first"));

        std::fs::write(&path, "a:\n  text: {en: second}\n").unwrap();
        assert_eq!(text(&loader).await.as_deref(), Some("first"), "still cached");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(text(&loader).await.as_deref(), Some("second"), "read again");

        std::fs::remove_file(&path).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(text(&loader).await.as_deref(), Some("second"), "the last good copy stays");
    }

    #[tokio::test]
    async fn a_missing_file_gives_no_help_texts() {
        let loader = HelpLoader::new().unwrap();
        assert!(loader.lookup("/no/such/file.yaml", Duration::from_secs(1), "a", None).await.is_none());
    }
}

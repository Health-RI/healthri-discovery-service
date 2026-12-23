// SPDX-License-Identifier: Apache-2.0
//! The filters of the catalogue: which facets of CKAN are offered, how they are grouped, and how the facets of an
//! answer of CKAN become the filters of the API.
//!
//! Ported from `CkanSearchFacetsMapper`, `FilterHelpTextService` and `RetrieveFiltersQuery` of the Java discovery
//! service. What is offered is configured; the defaults are those of that service.

use std::env;

use chrono::{DateTime, FixedOffset, Timelike};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::ckan::Ckan;
use crate::help;
use crate::lenient::{get, integer, text};
use crate::model::{Filter, FilterRange, ValueLabel};

const CKAN_SOURCE: &str = "ckan";
const DROPDOWN: &str = "DROPDOWN";
const DATETIME: &str = "DATETIME";
const NUMBER: &str = "NUMBER";
const RANGE_OPERATORS: [&str; 5] = ["=", ">", "<", ">=", "<="];

/// One filter of a group.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct FilterSpec {
    pub key: String,
    /// `DROPDOWN` (default), `DATETIME` or `NUMBER`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// The facets that together make this filter, such as the minimum and the maximum of an age.
    #[serde(rename = "rangeComposite")]
    pub range_composite: Vec<String>,
    /// The label of a filter that has no facet of its own to take a title from.
    pub label: Option<String>,
    /// The Solr field to ask min and max of, for filters whose range cannot come from the items of a facet.
    #[serde(rename = "statsField")]
    pub stats_field: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct FilterGroup {
    pub key: String,
    pub filters: Vec<FilterSpec>,
}

/// What the service offers as filters.
///
/// | variable | default | meaning |
/// |---|---|---|
/// | `DATASETS_FILTERS` | the facets of the filters of the groups | the facets asked of CKAN |
/// | `DATASETS_FILTER_GROUPS` | the groups `GENERAL` and `MORE` of the property list (below) | JSON: `[{"key":"…","filters":[{"key":"…","type":"DATETIME"}]}]` |
/// | `DATASETS_NO_GROUP_KEY` | `NO_GROUP` | the group of a filter that is in no group |
/// | `DATASETS_STATS_ENABLED` | `true` | ask CKAN for the min and max of the stats fields |
#[derive(Debug, Clone)]
pub struct DatasetSettings {
    pub facets: Vec<String>,
    pub no_group_key: String,
    pub stats_enabled: bool,
    pub groups: Vec<FilterGroup>,
    /// The filter specs by key; a key listed twice keeps the last spec, in the position of the first.
    metadata: Vec<(String, Metadata)>,
}

#[derive(Debug, Clone)]
struct Metadata {
    kind: String,
    group: String,
    range_composite: Vec<String>,
    label: Option<String>,
    stats_field: Option<String>,
}

impl DatasetSettings {
    pub fn from_env() -> Self {
        let variable = |name: &str| env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let groups = match variable("DATASETS_FILTER_GROUPS") {
            Some(json) => serde_json::from_str(&json).unwrap_or_else(|error| {
                tracing::error!("DATASETS_FILTER_GROUPS is not valid, the default groups are used: {error}");
                default_groups()
            }),
            None => default_groups(),
        };
        let facets = variable("DATASETS_FILTERS").map(|list| split(&list)).unwrap_or_else(|| facets_of(&groups));
        let no_group_key = variable("DATASETS_NO_GROUP_KEY").unwrap_or_else(|| "NO_GROUP".to_string());
        let stats_enabled = variable("DATASETS_STATS_ENABLED").map(|v| v.eq_ignore_ascii_case("true")).unwrap_or(true);
        Self::new(facets, groups, no_group_key, stats_enabled)
    }

    pub fn new(facets: Vec<String>, groups: Vec<FilterGroup>, no_group_key: String, stats_enabled: bool) -> Self {
        let mut metadata: Vec<(String, Metadata)> = Vec::new();
        for group in &groups {
            for filter in &group.filters {
                let entry = Metadata {
                    kind: filter.kind.clone().map(|k| k.to_uppercase()).unwrap_or_else(|| DROPDOWN.to_string()),
                    group: group.key.clone(),
                    range_composite: filter.range_composite.clone(),
                    label: filter.label.clone(),
                    stats_field: filter.stats_field.clone(),
                };
                match metadata.iter_mut().find(|(key, _)| *key == filter.key) {
                    Some(existing) => existing.1 = entry,
                    None => metadata.push((filter.key.clone(), entry)),
                }
            }
        }
        Self { facets, no_group_key, stats_enabled, groups, metadata }
    }

    fn metadata_of(&self, key: &str) -> Option<&Metadata> {
        self.metadata.iter().find(|(k, _)| k == key).map(|(_, m)| m)
    }

    /// `["a","b"]`, the facets as CKAN wants them in `facet.field`.
    pub fn selected_facet_field(&self) -> String {
        field_list(&self.facets)
    }

    /// The stats fields of the filters that need them, in the shape of `stats.field`.
    fn stats_fields(&self) -> Option<String> {
        if !self.stats_enabled {
            return None;
        }
        let mut fields: Vec<String> = Vec::new();
        for (_, metadata) in &self.metadata {
            if let Some(field) = &metadata.stats_field {
                if !fields.contains(field) {
                    fields.push(field.clone());
                }
            }
        }
        if fields.is_empty() {
            None
        } else {
            Some(field_list(&fields))
        }
    }

    /// Adds `stats` and `stats.field` to a request for CKAN when a configured filter needs them.
    pub fn apply_stats(&self, request: &mut Map<String, Value>) {
        if let Some(fields) = self.stats_fields() {
            request.insert("stats".into(), json!(true));
            request.insert("stats.field".into(), json!(fields));
        }
    }

    /// The group a filter is offered in on the filters page.
    pub fn group_of(&self, key: &str) -> String {
        self.groups
            .iter()
            .find(|group| group.filters.iter().any(|filter| filter.key == key))
            .map(|group| group.key.clone())
            .unwrap_or_else(|| self.no_group_key.clone())
    }

    /// The filters of the answer of CKAN to a search: its `search_facets`, with the ranges from its `stats`.
    pub fn map(&self, result: &Value) -> Vec<Filter> {
        let empty = Map::new();
        let facets = get(result, "search_facets").and_then(Value::as_object).unwrap_or(&empty);
        let stats = get(result, "stats")
            .and_then(|stats| get(stats, "stats_fields"))
            .and_then(Value::as_object)
            .unwrap_or(&empty);

        let mut filters: Vec<Filter> = Vec::new();
        let mut processed: Vec<String> = Vec::new();
        for (key, facet) in facets {
            if processed.contains(key) {
                continue;
            }
            if let Some(filter) = self.filter(key, facet, facets, stats, &mut processed) {
                put(&mut filters, filter);
            }
        }
        for (key, metadata) in &self.metadata {
            if (metadata.kind == DATETIME || metadata.kind == NUMBER)
                && filters.iter().all(|filter| filter.key.as_deref() != Some(key))
            {
                filters.push(self.range_filter(key, None, metadata, stats));
            }
        }
        // the order of the groups decides, not the order CKAN answers in, and a range that comes from stats has
        // no facet at all; a filter that is in no group stays last, in the order of CKAN
        filters.sort_by_key(|filter| self.position_of(filter.key.as_deref()));
        filters
    }

    /// The place of a filter in the groups, counting group after group.
    fn position_of(&self, key: Option<&str>) -> usize {
        key.and_then(|key| self.metadata.iter().position(|(k, _)| k == key)).unwrap_or(usize::MAX)
    }

    fn filter(
        &self,
        facet_key: &str,
        facet: &Value,
        facets: &Map<String, Value>,
        stats: &Map<String, Value>,
        processed: &mut Vec<String>,
    ) -> Option<Filter> {
        let mut key = facet_key.to_string();
        let mut metadata = self.metadata_of(facet_key);
        if metadata.is_none() {
            // the facet may be a component of a range
            if let Some((composite, component)) =
                self.metadata.iter().find(|(_, m)| m.range_composite.iter().any(|c| c == facet_key))
            {
                key = composite.clone();
                metadata = Some(component);
            }
        }
        let mut items = items_of(facet);
        if let Some(metadata) = metadata.filter(|m| !m.range_composite.is_empty()) {
            // the items of the components are the items of the filter; its own title is kept
            let mut merged = Vec::new();
            for component in &metadata.range_composite {
                if let Some(component_facet) = facets.get(component) {
                    merged.extend(items_of(component_facet));
                    processed.push(component.clone());
                }
            }
            if !merged.is_empty() {
                items = merged;
            }
        }
        if let Some(metadata) = metadata {
            if metadata.kind == DATETIME || metadata.kind == NUMBER {
                // a range made of several facets is titled by the facet of its own key, which CKAN translates; the
                // title of one of its parts says nothing of the whole
                let title_facet = if metadata.range_composite.is_empty() { Some(facet) } else { facets.get(&key) };
                return Some(self.range_filter_with(&key, title_facet, &items, metadata, stats));
            }
        }
        let kind = metadata.map(|m| m.kind.clone()).unwrap_or_else(|| DROPDOWN.to_string());
        Some(Filter {
            source: Some(CKAN_SOURCE.into()),
            r#type: Some(kind),
            key: Some(key),
            label: label(Some(facet), metadata),
            values: Some(items),
            group: metadata.map(|m| m.group.clone()),
            ..Default::default()
        })
    }

    fn range_filter(
        &self,
        key: &str,
        facet: Option<&Value>,
        metadata: &Metadata,
        stats: &Map<String, Value>,
    ) -> Filter {
        let items = facet.map(items_of).unwrap_or_default();
        self.range_filter_with(key, facet, &items, metadata, stats)
    }

    fn range_filter_with(
        &self,
        key: &str,
        facet: Option<&Value>,
        items: &[ValueLabel],
        metadata: &Metadata,
        stats: &Map<String, Value>,
    ) -> Filter {
        let range = stats_range(metadata, stats).or_else(|| {
            if metadata.kind == DATETIME {
                date_time_range(items)
            } else {
                number_range(items)
            }
        });
        Filter {
            source: Some(CKAN_SOURCE.into()),
            r#type: Some(metadata.kind.clone()),
            key: Some(key.to_string()),
            label: label(facet, Some(metadata))
                .filter(|_| facet.is_some() || metadata.stats_field.is_none())
                .or_else(|| stats_label(metadata, stats))
                .or_else(|| metadata.label.clone()),
            range,
            operators: Some(RANGE_OPERATORS.iter().map(|o| o.to_string()).collect()),
            group: Some(metadata.group.clone()),
            ..Default::default()
        }
    }

    /// The help texts of the filters, from CKAN. A failure leaves the filters without help texts.
    pub async fn enrich(&self, ckan: &Ckan, language: Option<&str>, filters: &mut [Filter]) {
        if filters.is_empty() {
            return;
        }
        let mut keys: Vec<String> = Vec::new();
        for filter in filters.iter() {
            if let Some(key) = filter.key.as_deref().filter(|key| !key.trim().is_empty()) {
                if !keys.iter().any(|k| k == key) {
                    keys.push(key.to_string());
                }
            }
        }
        let help_texts = match ckan.filter_help_texts(language, &keys).await {
            Ok(Value::Object(map)) => map,
            Ok(_) => return,
            Err(error) => {
                crate::observability::degraded("filter help texts", &error);
                return;
            }
        };
        if help_texts.is_empty() {
            return;
        }
        for filter in filters.iter_mut() {
            let help = filter
                .key
                .as_deref()
                .and_then(|key| help_texts.get(key))
                .and_then(Value::as_str)
                .map(|help| help.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|help| !help.is_empty());
            filter.help_text = help.map(help::text_only);
        }
    }
}

/// The filters of the property list of the Health-RI model 2.1.0: the ones that are always shown (`GENERAL`) and the ones
/// under "more filters" (`MORE`). Filters are never merged across properties: the type of the publisher and the type of
/// the creator are two filters.
fn default_groups() -> Vec<FilterGroup> {
    let dropdown = |key: &str| FilterSpec { key: key.into(), ..Default::default() };
    let range = |key: &str, kind: &str| FilterSpec { key: key.into(), kind: Some(kind.into()), ..Default::default() };
    let general = FilterGroup {
        key: "GENERAL".into(),
        filters: vec![
            dropdown("has_topic"),
            dropdown("health_condition_of_interest"),
            dropdown("health_theme"),
            dropdown("anatomical_location_covered"),
            dropdown("measurement_technique"),
            dropdown("access_rights"),
            dropdown("language"),
            dropdown("code_values"),
            dropdown("coding_system"),
            dropdown("publisher_name"),
            range("issued", "datetime"),
            range("number_of_records", "number"),
            FilterSpec {
                key: "typical_age".into(),
                kind: Some("number".into()),
                range_composite: vec!["min_typical_age".into(), "max_typical_age".into()],
                ..Default::default()
            },
        ],
    };
    let more = FilterGroup {
        key: "MORE".into(),
        filters: vec![
            dropdown("theme"),
            dropdown("tags"),
            dropdown("vocab_in_series_title"),
            range("modified", "datetime"),
            FilterSpec {
                key: "temporal_coverage".into(),
                kind: Some("datetime".into()),
                stats_field: Some("temporal_coverage_range".into()),
                ..Default::default()
            },
            range("number_of_unique_individuals", "number"),
            dropdown("frequency"),
            dropdown("dataset_status"),
            dropdown("applicable_legislation"),
            dropdown("conforms_to"),
            dropdown("is_referenced_by"),
            dropdown("legal_basis"),
            dropdown("purpose"),
            dropdown("personal_data"),
            dropdown("temporal_resolution"),
            dropdown("vocab_dcat_type"),
            dropdown("alternate_identifier_notation"),
            dropdown("creator_type"),
            dropdown("publisher_type"),
            dropdown("vocab_qualified_attribution_agent_name"),
            dropdown("vocab_qualified_attribution_role"),
            dropdown("was_generated_by_dct_type"),
        ],
    };
    vec![general, more]
}

/// The facets CKAN is asked for to make the filters of these groups: the facet of a filter, the facets of the parts of a
/// range made of several (and the key of the range, for its title), and none for a range that comes from stats
/// (`temporal_coverage`).
fn facets_of(groups: &[FilterGroup]) -> Vec<String> {
    let mut facets: Vec<String> = Vec::new();
    for filter in groups.iter().flat_map(|group| &group.filters) {
        let wanted: Vec<&String> = if !filter.range_composite.is_empty() {
            // the key of the range too: CKAN gives it a translated title, the parts have none that fits
            std::iter::once(&filter.key).chain(filter.range_composite.iter()).collect()
        } else if filter.stats_field.is_some() {
            Vec::new()
        } else {
            vec![&filter.key]
        };
        for facet in wanted {
            if !facets.contains(facet) {
                facets.push(facet.clone());
            }
        }
    }
    facets
}

fn split(list: &str) -> Vec<String> {
    list.split(',').map(|item| item.trim().to_string()).collect()
}

fn field_list(fields: &[String]) -> String {
    format!("[\"{}\"]", fields.join("\",\""))
}

/// A filter replaces the one of its key, in its place.
fn put(filters: &mut Vec<Filter>, filter: Filter) {
    match filters.iter_mut().find(|existing| existing.key == filter.key) {
        Some(existing) => *existing = filter,
        None => filters.push(filter),
    }
}

/// The values of a facet of CKAN: `name`, `display_name` and `count` of its items.
pub fn items_of(facet: &Value) -> Vec<ValueLabel> {
    get(facet, "items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| ValueLabel {
                    value: text(get(item, "name")),
                    label: text(get(item, "display_name")),
                    count: integer(get(item, "count")),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The title of the facet, else the configured label.
fn label(facet: Option<&Value>, metadata: Option<&Metadata>) -> Option<String> {
    facet.and_then(|facet| text(get(facet, "title"))).or_else(|| metadata.and_then(|m| m.label.clone()))
}

/// The label CKAN gives the stats of a range, in the language of the request (`temporal_coverage`).
fn stats_label(metadata: &Metadata, stats: &Map<String, Value>) -> Option<String> {
    stats.get(metadata.stats_field.as_deref()?).and_then(|field| text(get(field, "label")))
}

fn stats_range(metadata: &Metadata, stats: &Map<String, Value>) -> Option<FilterRange> {
    let field = stats.get(metadata.stats_field.as_deref()?)?;
    let min = text(get(field, "min"));
    let max = text(get(field, "max"));
    if min.is_none() && max.is_none() {
        return None;
    }
    Some(FilterRange { min, max })
}

/// The earliest and the latest of the datetimes among the items, in the notation of Java's `OffsetDateTime`.
fn date_time_range(items: &[ValueLabel]) -> Option<FilterRange> {
    let dates: Vec<DateTime<FixedOffset>> = items
        .iter()
        .filter_map(|item| item.value.as_deref())
        .filter_map(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
        .collect();
    let min = dates.iter().min()?;
    let max = dates.iter().max()?;
    Some(FilterRange { min: Some(offset_date_time(min)), max: Some(offset_date_time(max)) })
}

/// `OffsetDateTime.toString()`: seconds and fractions only when they are not zero, `Z` for UTC.
pub fn offset_date_time(date: &DateTime<FixedOffset>) -> String {
    let mut out = date.format("%Y-%m-%dT%H:%M").to_string();
    let nanos = date.nanosecond();
    if date.second() > 0 || nanos > 0 {
        out.push_str(&format!(":{:02}", date.second()));
    }
    if nanos > 0 {
        if nanos % 1_000_000 == 0 {
            out.push_str(&format!(".{:03}", nanos / 1_000_000));
        } else if nanos % 1_000 == 0 {
            out.push_str(&format!(".{:06}", nanos / 1_000));
        } else {
            out.push_str(&format!(".{nanos:09}"));
        }
    }
    let offset = date.offset().local_minus_utc();
    if offset == 0 {
        out.push('Z');
    } else {
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.abs();
        out.push_str(&format!("{sign}{:02}:{:02}", offset / 3600, offset % 3600 / 60));
        if offset % 60 != 0 {
            out.push_str(&format!(":{:02}", offset % 60));
        }
    }
    out
}

/// The smallest and the largest of the numbers among the items, as written.
fn number_range(items: &[ValueLabel]) -> Option<FilterRange> {
    let mut min: Option<(f64, String)> = None;
    let mut max: Option<(f64, String)> = None;
    for item in items {
        let Some(raw) = item.value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else { continue };
        if !raw.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E')) {
            continue;
        }
        let Ok(number) = raw.parse::<f64>() else { continue };
        if min.as_ref().is_none_or(|(m, _)| number < *m) {
            min = Some((number, raw.to_string()));
        }
        if max.as_ref().is_none_or(|(m, _)| number > *m) {
            max = Some((number, raw.to_string()));
        }
    }
    let (min, max) = (min.map(|m| m.1), max.map(|m| m.1));
    if min.is_none() && max.is_none() {
        return None;
    }
    Some(FilterRange { min, max })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> DatasetSettings {
        DatasetSettings::new(facets_of(&default_groups()), default_groups(), "NO_GROUP".into(), true)
    }

    #[test]
    fn selected_facets_are_a_json_list() {
        assert_eq!(
            DatasetSettings::new(vec!["a".into(), "b".into()], vec![], "NO_GROUP".into(), true).selected_facet_field(),
            "[\"a\",\"b\"]"
        );
    }

    #[test]
    fn dropdown_facets_become_filters_with_values() {
        let result = json!({"search_facets": {"theme": {"title": "Theme", "items": [{"name": "a", "display_name": "A", "count": 3}]}}});
        let filters = settings().map(&result);
        let theme = filters.iter().find(|f| f.key.as_deref() == Some("theme")).unwrap();
        assert_eq!(theme.label.as_deref(), Some("Theme"));
        assert_eq!(theme.r#type.as_deref(), Some("DROPDOWN"));
        assert_eq!(theme.group.as_deref(), Some("MORE"));
        assert_eq!(theme.values.as_ref().unwrap()[0].count, Some(3));
    }

    #[test]
    fn range_filters_missing_from_the_facets_are_added() {
        let filters = settings().map(&json!({"search_facets": {}}));
        let keys: Vec<_> = filters.iter().map(|f| f.key.clone().unwrap()).collect();
        assert_eq!(
            keys,
            vec![
                "issued",
                "number_of_records",
                "typical_age",
                "modified",
                "temporal_coverage",
                "number_of_unique_individuals"
            ]
        );
        assert_eq!(filters[0].operators.as_ref().unwrap().len(), 5);
        assert!(filters[0].range.is_none());
    }

    #[test]
    fn the_default_filters_are_those_of_the_property_list() {
        let settings = settings();
        let group = |key: &str| settings.group_of(key);

        // "yes" is a filter that is always shown, "yes (more filters)" is under more filters
        for key in [
            "has_topic",
            "health_condition_of_interest",
            "health_theme",
            "anatomical_location_covered",
            "language",
            "access_rights",
            "publisher_name",
            "issued",
            "typical_age",
        ] {
            assert_eq!(group(key), "GENERAL", "{key}");
        }
        for key in [
            "theme",
            "tags",
            "modified",
            "temporal_coverage",
            "vocab_in_series_title",
            "creator_type",
            "publisher_type",
            "applicable_legislation",
            "vocab_qualified_attribution_role",
        ] {
            assert_eq!(group(key), "MORE", "{key}");
        }
        // the filter on a distribution property is gone
        assert_eq!(group("res_format"), "NO_GROUP");
    }

    #[test]
    fn the_default_facets_are_those_of_the_filters_and_the_parts_of_their_ranges() {
        let facets = facets_of(&default_groups());

        assert!(facets.contains(&"has_topic".to_string()));
        assert!(facets.contains(&"min_typical_age".to_string()) && facets.contains(&"max_typical_age".to_string()));
        // a range made of parts is asked by its own key as well, for its title; one that comes from stats has no facet
        assert!(facets.contains(&"typical_age".to_string()));
        assert!(!facets.contains(&"temporal_coverage".to_string()));
        assert_eq!(facets.len(), facets.iter().collect::<std::collections::HashSet<_>>().len());
    }

    #[test]
    fn ranges_come_from_the_items() {
        let result = json!({"search_facets": {
            "modified": {"title": "Modified", "items": [
                {"name": "2024-05-01T10:00:00+00:00", "display_name": "x", "count": 1},
                {"name": "2023-01-01T00:00:00+00:00", "display_name": "y", "count": 1}]},
            "number_of_records": {"title": "Records", "items": [
                {"name": "10", "display_name": "10", "count": 1}, {"name": "2", "display_name": "2", "count": 1}]}
        }});
        let filters = settings().map(&result);
        let modified = filters.iter().find(|f| f.key.as_deref() == Some("modified")).unwrap();
        let range = modified.range.as_ref().unwrap();
        assert_eq!(range.min.as_deref(), Some("2023-01-01T00:00Z"));
        assert_eq!(range.max.as_deref(), Some("2024-05-01T10:00Z"));
        let records = filters.iter().find(|f| f.key.as_deref() == Some("number_of_records")).unwrap();
        assert_eq!(records.range.as_ref().unwrap().min.as_deref(), Some("2"));
        assert_eq!(records.range.as_ref().unwrap().max.as_deref(), Some("10"));
    }

    #[test]
    fn stats_win_over_the_items() {
        let groups = vec![FilterGroup {
            key: "G".into(),
            filters: vec![FilterSpec {
                key: "temporal_coverage".into(),
                kind: Some("datetime".into()),
                label: Some("Temporal coverage".into()),
                stats_field: Some("temporal_coverage_range".into()),
                ..Default::default()
            }],
        }];
        let settings = DatasetSettings::new(vec!["x".into()], groups, "NO_GROUP".into(), true);
        let mut request = Map::new();
        settings.apply_stats(&mut request);
        assert_eq!(request["stats.field"], json!("[\"temporal_coverage_range\"]"));
        let result = json!({"search_facets": {}, "stats": {"stats_fields": {"temporal_coverage_range": {"min": "2000-01-01T00:00:00Z", "max": "2020-01-01T00:00:00Z"}}}});
        let filters = settings.map(&result);
        assert_eq!(filters[0].label.as_deref(), Some("Temporal coverage"));
        assert_eq!(filters[0].range.as_ref().unwrap().max.as_deref(), Some("2020-01-01T00:00:00Z"));
    }

    #[test]
    fn components_of_a_range_are_merged_under_the_configured_label() {
        let groups = vec![FilterGroup {
            key: "G".into(),
            filters: vec![FilterSpec {
                key: "typical_age".into(),
                kind: Some("number".into()),
                range_composite: vec!["min_typical_age".into(), "max_typical_age".into()],
                label: Some("Age".into()),
                ..Default::default()
            }],
        }];
        let settings = DatasetSettings::new(vec!["x".into()], groups, "NO_GROUP".into(), true);
        let result = json!({"search_facets": {
            "min_typical_age": {"title": "Min", "items": [{"name": "3", "display_name": "3", "count": 1}]},
            "max_typical_age": {"title": "Max", "items": [{"name": "80", "display_name": "80", "count": 1}]}}});
        let filters = settings.map(&result);
        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].key.as_deref(), Some("typical_age"));
        assert_eq!(filters[0].label.as_deref(), Some("Age"));
        assert_eq!(filters[0].range.as_ref().unwrap().min.as_deref(), Some("3"));
        assert_eq!(filters[0].range.as_ref().unwrap().max.as_deref(), Some("80"));
    }

    #[test]
    fn a_range_made_of_parts_is_titled_by_the_facet_of_its_own_key_when_ckan_gives_one() {
        let result = json!({"search_facets": {
            "max_typical_age": {"title": "Maximum", "items": [{"name": "80", "display_name": "80", "count": 1}]},
            "min_typical_age": {"title": "Minimum", "items": [{"name": "3", "display_name": "3", "count": 1}]},
            "typical_age": {"title": "Leeftijdsbereik", "items": []}}});
        let filters = settings().map(&result);
        let age = filters.iter().find(|f| f.key.as_deref() == Some("typical_age")).unwrap();

        assert_eq!(age.label.as_deref(), Some("Leeftijdsbereik"));
        assert_eq!(age.range.as_ref().unwrap().min.as_deref(), Some("3"));
        assert_eq!(age.range.as_ref().unwrap().max.as_deref(), Some("80"));
    }

    #[test]
    fn a_range_from_stats_is_labelled_by_ckan_in_the_language_of_the_request() {
        let result = json!({"search_facets": {}, "stats": {"stats_fields": {"temporal_coverage_range":
            {"min": "2015-02-02T00:00:00Z", "max": "2021-12-31T00:00:00Z", "label": "Temporele dekking"}}}});
        let filters = settings().map(&result);
        let temporal = filters.iter().find(|f| f.key.as_deref() == Some("temporal_coverage")).unwrap();

        assert_eq!(temporal.label.as_deref(), Some("Temporele dekking"));
        // the defaults carry no literal label: without the label of CKAN there is none
        let without = settings().map(&json!({"search_facets": {}}));
        let temporal = without.iter().find(|f| f.key.as_deref() == Some("temporal_coverage")).unwrap();
        assert_eq!(temporal.label, None);
    }

    #[test]
    fn the_order_of_the_groups_decides_the_order_of_the_filters() {
        let spec = |key: &str, kind: Option<&str>, stats: Option<&str>| FilterSpec {
            key: key.into(),
            kind: kind.map(String::from),
            stats_field: stats.map(String::from),
            ..Default::default()
        };
        let groups = vec![
            FilterGroup {
                key: "A".into(),
                filters: vec![spec("zeta", None, None), spec("range", Some("datetime"), Some("range_field"))],
            },
            FilterGroup { key: "B".into(), filters: vec![spec("alpha", None, None)] },
        ];
        // `alpha` comes first from CKAN, `other` is in no group, `range` has no facet at all
        let settings = DatasetSettings::new(vec!["alpha".into(), "zeta".into()], groups, "NO_GROUP".into(), true);
        let result = json!({"search_facets": {
            "alpha": {"title": "Alpha", "items": []},
            "other": {"title": "Other", "items": []},
            "zeta": {"title": "Zeta", "items": []}
        }, "stats": {"stats_fields": {"range_field": {"min": "2000-01-01T00:00:00Z", "max": "2020-01-01T00:00:00Z"}}}});
        let keys: Vec<_> = settings.map(&result).into_iter().map(|f| f.key.unwrap()).collect();
        assert_eq!(keys, ["zeta", "range", "alpha", "other"]);
    }

    #[test]
    fn offset_date_times_are_written_like_java() {
        let parse = |s| DateTime::parse_from_rfc3339(s).unwrap();
        assert_eq!(offset_date_time(&parse("2024-05-01T10:00:00Z")), "2024-05-01T10:00Z");
        assert_eq!(offset_date_time(&parse("2024-05-01T10:00:05.250+02:00")), "2024-05-01T10:00:05.250+02:00");
    }

    #[test]
    fn a_filter_in_no_group_gets_the_default_key() {
        assert_eq!(settings().group_of("theme"), "MORE");
        assert_eq!(settings().group_of("unknown"), "NO_GROUP");
    }
}

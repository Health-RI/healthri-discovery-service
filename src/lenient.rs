// SPDX-License-Identifier: Apache-2.0
//! Tolerant readers for what CKAN sends.
//!
//! The shape of a CKAN field depends on the metadata profile of the deployment: one value where another serves
//! a list, a text where another serves an object, `{}` or `""` for nothing. These readers accept every shape the
//! discovery service has always accepted, and read anything else as absent: one odd value must not make a whole
//! dataset unreadable.

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, Offset, Timelike, TimeZone, Utc};
use serde_json::Value;

use crate::model::{Agent, ContactPoint, OpeningHours, SpatialCoverage, TimeWindow, ValueLabel};

pub type V<'a> = Option<&'a Value>;

/// The member of a JSON object, `None` when it is absent or null.
pub fn get<'a>(value: &'a Value, key: &str) -> V<'a> {
    value.get(key).filter(|member| !member.is_null())
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn trimmed(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

fn first_not_blank(candidates: &[Option<String>]) -> Option<String> {
    candidates.iter().flatten().find(|c| !is_blank(c)).cloned()
}

/// A scalar as text, as Jackson coerces it. Lists and objects are not a text.
pub fn text(value: V) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The items of a list field: a list, one value taken as a list of one, or `{}` taken as an empty list.
fn items(value: V) -> Option<Vec<&Value>> {
    match value? {
        Value::Null => None,
        Value::Array(list) => Some(list.iter().collect()),
        Value::Object(map) if map.is_empty() => Some(Vec::new()),
        Value::String(s) if s.is_empty() => Some(Vec::new()),
        other => Some(vec![other]),
    }
}

pub fn texts(value: V) -> Option<Vec<String>> {
    Some(items(value)?.into_iter().filter_map(|item| text(Some(item))).collect())
}

/// The first entry of a list of texts: the deprecated single-valued fields of the API.
pub fn first(list: &Option<Vec<String>>) -> Option<String> {
    list.as_ref().and_then(|l| l.first().cloned())
}

pub fn integer(value: V) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn float(value: V) -> Option<f32> {
    match value? {
        Value::Number(n) => n.as_f64().map(|f| f as f32),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn boolean(value: V) -> Option<bool> {
    match value? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

// --- value and label ------------------------------------------------------------------------------------------

/// A value and label as CKAN sends it: an object, or a plain text.
#[derive(Debug, Clone, Default)]
pub struct CkanValueLabel {
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub count: Option<i64>,
}

pub fn ckan_value_label(value: V) -> Option<CkanValueLabel> {
    match value? {
        Value::String(s) => {
            let normalized = trimmed(Some(s.clone()))?;
            Some(CkanValueLabel { name: Some(normalized.clone()), display_name: Some(normalized), count: None })
        }
        Value::Object(map) => {
            let member = |key: &str| trimmed(text(map.get(key).filter(|v| !v.is_null())));
            let name = member("name");
            let display_name = first_not_blank(&[member("display_name"), member("displayName"), name.clone()]);
            let count = map.get("count").and_then(|c| c.as_i64());
            Some(CkanValueLabel { name, display_name, count })
        }
        _ => None,
    }
}

/// The value and label of the API: both are filled from the one that exists.
pub fn to_value_label(ckan: &CkanValueLabel) -> Option<ValueLabel> {
    let value = trimmed(ckan.name.clone());
    let label = trimmed(ckan.display_name.clone());
    if value.is_none() && label.is_none() {
        return None;
    }
    Some(ValueLabel {
        value: value.clone().or_else(|| label.clone()),
        label: label.or(value),
        count: ckan.count,
    })
}

pub fn value_label(value: V) -> Option<ValueLabel> {
    to_value_label(&ckan_value_label(value)?)
}

pub fn value_labels(value: V) -> Option<Vec<ValueLabel>> {
    Some(items(value)?.into_iter().filter_map(|item| value_label(Some(item))).collect())
}

/// The first entry of a list of values and labels that has one.
pub fn first_value_label(value: V) -> Option<ValueLabel> {
    value_labels(value)?.into_iter().next()
}

// --- rights statements ----------------------------------------------------------------------------------------

/// The text of a statement per language: the English text, or else the first language with a text.
fn text_per_language(value: V) -> Option<String> {
    match value? {
        Value::String(s) => trimmed(Some(s.clone())),
        Value::Object(map) => {
            let mut first = None;
            for (language, entry) in map {
                let t = trimmed(text(Some(entry)));
                if language == "en" && t.is_some() {
                    return t;
                }
                if first.is_none() {
                    first = t;
                }
            }
            first
        }
        _ => None,
    }
}

/// A rights statement as a value and label: the value is the IRI, or the text when there is no IRI.
pub fn rights(value: V) -> Vec<ValueLabel> {
    items(value)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let (uri, label) = match item {
                Value::String(s) => (None, trimmed(Some(s.clone()))),
                Value::Object(map) => (
                    trimmed(text(map.get("uri").filter(|v| !v.is_null()))),
                    first_not_blank(&[
                        trimmed(text(map.get("label").filter(|v| !v.is_null()))),
                        text_per_language(map.get("label_translated").filter(|v| !v.is_null())),
                    ]),
                ),
                _ => return None,
            };
            let value = first_not_blank(&[uri.clone(), label.clone()])?;
            Some(ValueLabel { label: first_not_blank(&[label, uri]), value: Some(value), count: None })
        })
        .collect()
}

// --- dates ----------------------------------------------------------------------------------------------------

/// CKAN serves a date as an offset timestamp, as a local timestamp (read as UTC) or as a plain date (midnight
/// UTC). A value that is none of these is absent: one malformed date must not make the dataset unreadable.
pub fn parse_date(date: &str) -> Option<DateTime<FixedOffset>> {
    if is_blank(date) {
        return None;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(date) {
        return Some(parsed);
    }
    // An offset timestamp without seconds (2020-01-01T10:00Z), which ISO_OFFSET_DATE_TIME accepts
    if let Some(parsed) = offset_without_seconds(date) {
        return Some(parsed);
    }
    if let Ok(day) = NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        return Some(Utc.fix().from_utc_datetime(&day.and_hms_opt(0, 0, 0)?));
    }
    let local = NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M"))
        .ok()?;
    // Fractions of a second are dropped
    let truncated = local.with_nanosecond(0).unwrap_or(local);
    Some(Utc.fix().from_utc_datetime(&truncated))
}

fn offset_without_seconds(date: &str) -> Option<DateTime<FixedOffset>> {
    let normalized = regex::Regex::new(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2})(Z|[+-]\d{2}:\d{2})$")
        .ok()?
        .captures(date)
        .map(|c| format!("{}:00{}", &c[1], &c[2]))?;
    DateTime::parse_from_rfc3339(&normalized).ok()
}

/// A date as the API writes it: ISO offset date-time, fractions only when there are some, `Z` for UTC.
pub fn format_date(date: &DateTime<FixedOffset>) -> String {
    let mut out = date.format("%Y-%m-%dT%H:%M:%S").to_string();
    let nanos = date.nanosecond();
    if nanos != 0 {
        let fraction = format!("{nanos:09}");
        out.push('.');
        out.push_str(fraction.trim_end_matches('0'));
    }
    let offset = date.offset().local_minus_utc();
    if offset == 0 {
        out.push('Z');
    } else {
        let sign = if offset < 0 { '-' } else { '+' };
        let abs = offset.abs();
        out.push_str(&format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60));
    }
    out
}

pub fn date(value: V) -> Option<String> {
    parse_date(&text(value)?).map(|d| format_date(&d))
}

// --- small structures -----------------------------------------------------------------------------------------

/// A list of periods: those with a start or an end.
pub fn time_windows(value: V) -> Option<Vec<TimeWindow>> {
    let windows = items(value)?
        .into_iter()
        .filter(|item| {
            let has = |key: &str| text(get(item, key)).is_some_and(|t| !is_blank(&t));
            has("start") || has("end")
        })
        .map(|item| TimeWindow { start: date(get(item, "start")), end: date(get(item, "end")) })
        .collect();
    Some(windows)
}

pub fn contact_points(value: V) -> Option<Vec<ContactPoint>> {
    Some(
        items(value)?
            .into_iter()
            .filter(|item| item.is_object())
            .map(|item| ContactPoint {
                name: text(get(item, "name")),
                email: text(get(item, "email")),
                url: texts(get(item, "url")),
                identifier: text(get(item, "identifier")),
            })
            .collect(),
    )
}

fn opening_hours(value: V) -> Option<Vec<OpeningHours>> {
    Some(
        items(value)?
            .into_iter()
            .filter(|item| item.is_object())
            .map(|item| OpeningHours { description: text(get(item, "description")), frequency: texts(get(item, "frequency")) })
            .collect(),
    )
}

pub fn agent(value: &Value) -> Agent {
    let email = texts(get(value, "email"));
    let url = texts(get(value, "url"));
    Agent {
        uri: text(get(value, "uri")),
        name: text(get(value, "name")),
        email: first(&email),
        emails: email.clone(),
        url: first(&url),
        urls: url.clone(),
        telephone: texts(get(value, "telephone")),
        opening_hours: opening_hours(get(value, "opening_hours")).unwrap_or_default(),
        special_opening_hours: opening_hours(get(value, "special_opening_hours")).unwrap_or_default(),
        homepage: text(get(value, "homepage")),
        r#type: value_label(get(value, "type")),
        publisher_note: text(get(value, "publisher_note")),
        publisher_type: value_labels(get(value, "publisher_type")).unwrap_or_default(),
        identifier: texts(get(value, "identifier")),
        country: value_labels(get(value, "country")).unwrap_or_default(),
        acted_on_behalf_of: agents(get(value, "actedOnBehalfOf")).unwrap_or_default(),
        spatial: None,
    }
}

pub fn agents(value: V) -> Option<Vec<Agent>> {
    Some(items(value)?.into_iter().filter(|item| item.is_object()).map(agent).collect())
}

pub fn spatial_coverage(value: V) -> Option<Vec<SpatialCoverage>> {
    Some(
        items(value)?
            .into_iter()
            .filter(|item| item.is_object())
            .map(|item| SpatialCoverage {
                uri: value_label(get(item, "uri")),
                text: text(get(item, "text")),
                geom: text(get(item, "geom")),
                bbox: text(get(item, "bbox")),
                centroid: text(get(item, "centroid")),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_single_value_is_read_as_a_list_of_one() {
        assert_eq!(texts(Some(&json!("a"))), Some(vec!["a".into()]));
        assert_eq!(texts(Some(&json!(["a", "b"]))), Some(vec!["a".into(), "b".into()]));
    }

    #[test]
    fn an_empty_object_is_an_empty_list_and_null_is_absent() {
        assert_eq!(texts(Some(&json!({}))), Some(vec![]));
        assert_eq!(texts(None), None);
        assert_eq!(texts(get(&json!({"a": null}), "a")), None);
    }

    #[test]
    fn a_value_label_is_an_object_or_a_text() {
        let from_text = value_label(Some(&json!("http://x/y"))).unwrap();
        assert_eq!((from_text.value.as_deref(), from_text.label.as_deref()), (Some("http://x/y"), Some("http://x/y")));
        let from_object = value_label(Some(&json!({"name": "n", "display_name": "N", "count": 3}))).unwrap();
        assert_eq!((from_object.value.as_deref(), from_object.label.as_deref(), from_object.count), (Some("n"), Some("N"), Some(3)));
        let only_name = value_label(Some(&json!({"name": "n"}))).unwrap();
        assert_eq!(only_name.label.as_deref(), Some("n"));
        assert!(value_label(Some(&json!({}))).is_none());
        assert!(value_label(Some(&json!(["a"]))).is_none());
    }

    #[test]
    fn dates_are_read_in_the_three_shapes_ckan_serves() {
        assert_eq!(date(Some(&json!("2022-02-14T14:08:30.670000+00:00"))).as_deref(), Some("2022-02-14T14:08:30.67Z"));
        assert_eq!(date(Some(&json!("2022-02-14"))).as_deref(), Some("2022-02-14T00:00:00Z"));
        assert_eq!(date(Some(&json!("2022-02-14T10:00:00.123456"))).as_deref(), Some("2022-02-14T10:00:00Z"));
        assert_eq!(date(Some(&json!("2022-02-14T10:00:00+02:00"))).as_deref(), Some("2022-02-14T10:00:00+02:00"));
        assert_eq!(date(Some(&json!("2020-01-01T10:00Z"))).as_deref(), Some("2020-01-01T10:00:00Z"));
        assert_eq!(date(Some(&json!("not a date"))), None);
    }

    #[test]
    fn rights_are_texts_or_statements() {
        let list = rights(Some(&json!(["free text", {"uri": "http://r", "label": "R"}, {"uri": "http://only"}, {}])));
        assert_eq!(list.len(), 3);
        assert_eq!((list[0].value.as_deref(), list[0].label.as_deref()), (Some("free text"), Some("free text")));
        assert_eq!((list[1].value.as_deref(), list[1].label.as_deref()), (Some("http://r"), Some("R")));
        assert_eq!((list[2].value.as_deref(), list[2].label.as_deref()), (Some("http://only"), Some("http://only")));
    }

    #[test]
    fn a_period_needs_a_start_or_an_end() {
        let windows = time_windows(Some(&json!([{"start": "2020-01-01"}, {"start": "", "end": ""}, {"end": "2021-01-01T00:00:00+00:00"}]))).unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].start.as_deref(), Some("2020-01-01T00:00:00Z"));
        assert_eq!(windows[1].end.as_deref(), Some("2021-01-01T00:00:00Z"));
    }
}

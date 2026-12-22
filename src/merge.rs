// SPDX-License-Identifier: Apache-2.0
//! Filter values that carry the same label, such as two languages both shown as "English".
//!
//! Harvested sources name one thing with the IRI of different vocabularies: the English of the Library of Congress
//! and of the EU authority list are two facet values in CKAN. A user sees two "English" entries, each with part of
//! the count. This module offers them as one value, whose `value` holds all the IRIs, separated by a space (an IRI
//! holds no space). The search reads that value back as an alternative of IRIs, see [`values_of`].
//!
//! It is done per filter, never across filters: two values merge only if they are in the same facet.
//! Only values that are IRIs and have a label of their own merge. A tag or a name that is its own label is already
//! one value, and a value without a label cannot be told apart from another one.

use serde_json::{json, Map, Value};
use tokio::task::JoinSet;

use crate::ckan::Ckan;
use crate::lenient::{get as member, integer};
use crate::model::{Filter, ValueLabel};

const DROPDOWN: &str = "DROPDOWN";

/// A value that is the merge of several IRIs, to be counted again.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub key: String,
    pub value: String,
}

fn is_iri(value: &str) -> bool {
    ["http://", "https://", "urn:"].iter().any(|scheme| value.starts_with(scheme))
        && !value.contains(char::is_whitespace)
}

/// The values a filter value stands for: the IRIs of a merged value, else the value itself.
pub fn values_of(value: &str) -> Vec<&str> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() > 1 && parts.iter().all(|part| is_iri(part)) {
        parts
    } else {
        vec![value]
    }
}

fn same_label(label: &str) -> String {
    label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The merge key of a value, or `None` when it must stay as it is.
fn merge_key(item: &ValueLabel) -> Option<String> {
    let (value, label) = (item.value.as_deref()?, item.label.as_deref()?);
    if !is_iri(value) || label.trim().is_empty() || label.trim() == value {
        return None;
    }
    Some(same_label(label))
}

/// Joins the values of each dropdown filter that have the same label. The count of a merged value is the sum of its
/// parts for now: [`exact_counts`] replaces it with the number of datasets that have any of them.
pub fn merge_equal_labels(filters: &mut [Filter]) -> Vec<Merged> {
    let mut merged = Vec::new();
    for filter in filters.iter_mut() {
        if filter.r#type.as_deref() != Some(DROPDOWN) {
            continue;
        }
        let (Some(key), Some(values)) = (filter.key.clone(), filter.values.as_mut()) else { continue };
        let merges = merge_values(values);
        merged.extend(merges.into_iter().map(|value| Merged { key: key.clone(), value }));
    }
    merged
}

fn merge_values(values: &mut Vec<ValueLabel>) -> Vec<String> {
    let keys: Vec<Option<String>> = values.iter().map(merge_key).collect();
    let is_shared = |index: usize| {
        keys[index].as_ref().is_some_and(|key| keys.iter().filter(|other| other.as_ref() == Some(key)).count() > 1)
    };
    if !(0..values.len()).any(is_shared) {
        return Vec::new();
    }

    let mut result: Vec<ValueLabel> = Vec::new();
    let mut joined: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for index in 0..values.len() {
        if !is_shared(index) {
            result.push(values[index].clone());
            continue;
        }
        let key = keys[index].clone().unwrap_or_default();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key.clone());
        let group: Vec<&ValueLabel> =
            (0..values.len()).filter(|i| keys[*i].as_deref() == Some(key.as_str())).map(|i| &values[i]).collect();
        // The label of the part with the most datasets; the first of equals
        let mut label_source = group[0];
        for part in &group {
            if part.count.unwrap_or(0) > label_source.count.unwrap_or(0) {
                label_source = part;
            }
        }
        let value = group.iter().filter_map(|part| part.value.as_deref()).collect::<Vec<_>>().join(" ");
        let count = group.iter().filter_map(|part| part.count).sum::<i64>();
        joined.push(value.clone());
        result.push(ValueLabel { value: Some(value), label: label_source.label.clone(), count: Some(count) });
    }
    // CKAN lists a facet by count; a merged value may now be above its neighbours
    result.sort_by_key(|item| std::cmp::Reverse(item.count.unwrap_or(0)));
    *values = result;
    joined
}

/// The `fq` clause of a merged value: any of its IRIs.
pub fn any_of(key: &str, value: &str) -> String {
    let alternatives: Vec<String> = values_of(value).iter().map(|iri| format!("\"{iri}\"")).collect();
    format!("{key}:({})", alternatives.join(" OR "))
}

/// The number of datasets that have any of the IRIs of each merged value, within the search that was asked: the sum
/// of the parts counts a dataset twice that has two of them. A failed count leaves the sum.
pub async fn exact_counts(
    ckan: &Ckan,
    language: Option<&str>,
    search: &Map<String, Value>,
    filters: &mut [Filter],
    merged: &[Merged],
) {
    if merged.is_empty() {
        return;
    }
    let mut base = Map::new();
    for key in ["q", "defType", "qf", "ext_temporal_min", "ext_temporal_max"] {
        if let Some(value) = search.get(key) {
            base.insert(key.into(), value.clone());
        }
    }
    base.insert("rows".into(), json!(0));
    let asked = search.get("fq").and_then(Value::as_str).filter(|fq| !fq.trim().is_empty());

    let mut calls = JoinSet::new();
    for (index, merge) in merged.iter().enumerate() {
        let clause = any_of(&merge.key, &merge.value);
        let fq = match asked {
            Some(asked) => format!("{asked} AND {clause}"),
            None => clause,
        };
        let mut request = base.clone();
        request.insert("fq".into(), json!(fq));
        let (ckan, language) = (ckan.clone(), language.map(String::from));
        calls.spawn(crate::observability::in_request_context(async move {
            (index, ckan.package_search(language.as_deref(), &Value::Object(request)).await)
        }));
    }
    while let Some(done) = calls.join_next().await {
        let Ok((index, answer)) = done else { continue };
        let count = match answer {
            Ok(result) => integer(member(&result, "count")),
            Err(error) => {
                tracing::warn!("Could not count the merged filter value: {error}");
                None
            }
        };
        let (Some(count), Some(merge)) = (count, merged.get(index)) else { continue };
        let target = filters
            .iter_mut()
            .filter(|filter| filter.key.as_deref() == Some(merge.key.as_str()))
            .filter_map(|filter| filter.values.as_mut())
            .flatten()
            .find(|item| item.value.as_deref() == Some(merge.value.as_str()));
        if let Some(item) = target {
            item.count = Some(count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOC: &str = "http://id.loc.gov/vocabulary/iso639-1/en";
    const EU: &str = "http://publications.europa.eu/resource/authority/language/ENG";
    const NL: &str = "http://publications.europa.eu/resource/authority/language/NLD";

    fn item(value: &str, label: &str, count: i64) -> ValueLabel {
        ValueLabel { value: Some(value.into()), label: Some(label.into()), count: Some(count) }
    }

    fn filter(key: &str, values: Vec<ValueLabel>) -> Filter {
        Filter { key: Some(key.into()), r#type: Some(DROPDOWN.into()), values: Some(values), ..Default::default() }
    }

    #[test]
    fn values_with_one_label_become_one_value() {
        let mut filters =
            vec![filter("language", vec![item(LOC, "English", 762), item(NL, "Dutch", 25), item(EU, "english ", 33)])];

        let merged = merge_equal_labels(&mut filters);

        let values = filters[0].values.clone().unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0], item(&format!("{LOC} {EU}"), "English", 795));
        assert_eq!(values[1], item(NL, "Dutch", 25));
        assert_eq!(merged, vec![Merged { key: "language".into(), value: format!("{LOC} {EU}") }]);
    }

    #[test]
    fn the_same_label_in_two_filters_stays_two_values() {
        let mut filters =
            vec![filter("language", vec![item(LOC, "English", 1)]), filter("theme", vec![item(EU, "English", 1)])];

        assert!(merge_equal_labels(&mut filters).is_empty());
        assert_eq!(filters[0].values.as_ref().unwrap().len(), 1);
        assert_eq!(filters[1].values.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn values_that_are_their_own_label_or_not_iris_are_left_alone() {
        let mut filters = vec![filter(
            "tags",
            vec![item("heart", "heart", 3), item("Heart", "heart", 2), item(LOC, LOC, 1), item(EU, EU, 1)],
        )];

        assert!(merge_equal_labels(&mut filters).is_empty());
        assert_eq!(filters[0].values.as_ref().unwrap().len(), 4);
    }

    #[test]
    fn a_merged_value_is_read_back_as_its_iris() {
        assert_eq!(values_of(&format!("{LOC} {EU}")), vec![LOC, EU]);
        assert_eq!(values_of(LOC), vec![LOC]);
        assert_eq!(values_of("blood pressure"), vec!["blood pressure"]);
        assert_eq!(any_of("language", &format!("{LOC} {EU}")), format!("language:(\"{LOC}\" OR \"{EU}\")"));
    }
}

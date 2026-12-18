// SPDX-License-Identifier: Apache-2.0
//! From a CKAN package to the datasets of the discovery API: a searched dataset, a retrieved dataset, a
//! distribution and the series a dataset is in.
//!
//! The rules are those of the discovery service this one replaces: the single-valued fields of the API hold the
//! first entry of their list, a distribution that is a sample or an analytics distribution is listed under
//! `samples` or `analytics` and not under `distributions`, and so on.

use std::collections::HashSet;

use serde_json::Value;

use crate::lenient::{
    agents, boolean, contact_points, date, first, first_value_label, float, get, integer, parse_date, rights,
    spatial_coverage, text, texts, time_windows, value_label, value_labels, V,
};
use crate::model::*;

fn non_blank(text: &str) -> bool {
    !text.trim().is_empty()
}

fn trim_to_none(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

// --- keywords, series, types ----------------------------------------------------------------------------------

/// The keywords of a package: CKAN selected them in the language of the request.
pub fn keywords(package: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let entries: Vec<String> = match get(package, "tags") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|tag| match tag {
                Value::String(s) => Some(s.clone()),
                // A tag as CKAN stores it, when the package was not translated
                Value::Object(map) => ["display_name", "name"]
                    .iter()
                    .find_map(|key| map.get(*key).and_then(Value::as_str))
                    .map(str::to_string),
                _ => None,
            })
            .collect(),
        Some(Value::String(s)) => s.split(',').map(str::to_string).collect(),
        _ => Vec::new(),
    };
    for entry in entries {
        let trimmed = entry.trim().to_string();
        if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
            out.push(trimmed);
        }
    }
    out
}

fn uri_set(package: &Value, key: &str) -> HashSet<String> {
    texts(get(package, key)).unwrap_or_default().into_iter().collect()
}

fn resources(package: &Value) -> Vec<&Value> {
    match get(package, "resources") {
        Some(Value::Array(list)) => list.iter().filter(|r| r.is_object()).collect(),
        _ => Vec::new(),
    }
}

fn resource_uri(resource: &Value) -> Option<String> {
    text(get(resource, "uri"))
}

/// The distributions that are neither a sample nor an analytics distribution.
fn plain_resources(package: &Value) -> Vec<&Value> {
    let mut excluded = uri_set(package, "sample");
    excluded.extend(uri_set(package, "analytics"));
    resources(package)
        .into_iter()
        .filter(|resource| resource_uri(resource).is_none_or(|uri| !excluded.contains(&uri)))
        .collect()
}

fn resources_listed_in(package: &Value, key: &str) -> Vec<RetrievedDistribution> {
    let wanted = uri_set(package, key);
    if wanted.is_empty() {
        return Vec::new();
    }
    resources(package)
        .into_iter()
        .filter(|resource| resource_uri(resource).is_some_and(|uri| wanted.contains(&uri)))
        .map(distribution)
        .collect()
}

pub fn is_dataset_series(package: &Value) -> bool {
    let name = match get(package, "type") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Object(map)) => ["name", "display_name"]
            .iter()
            .find_map(|key| map.get(*key).and_then(Value::as_str).filter(|s| non_blank(s)))
            .map(str::to_string),
        _ => None,
    };
    name.is_some_and(|n| n.trim().eq_ignore_ascii_case("dataset_series"))
}

fn distinct_series_references(package: &Value) -> usize {
    let mut seen = HashSet::new();
    for reference in texts(get(package, "in_series")).unwrap_or_default() {
        let trimmed = reference.trim();
        if !trimmed.is_empty() {
            seen.insert(trimmed.to_string());
        }
    }
    seen.len()
}

/// The one type a search result shows: the first usable DCAT type, else the CKAN dataset type.
fn dataset_type(package: &Value) -> Option<String> {
    let labels = value_labels(get(package, "dcat_type")).unwrap_or_default();
    // The label first, then the value, of each type
    for label in &labels {
        for candidate in [&label.label, &label.value] {
            if let Some(found) = trim_to_none(candidate.clone()) {
                return Some(found);
            }
        }
    }
    trim_to_none(text(get(package, "dataset_type")))
}

// --- the search result ----------------------------------------------------------------------------------------

pub fn searched_dataset(package: &Value) -> SearchedDataset {
    let windows = time_windows(get(package, "temporal_coverage"));
    let start = temporal_bound(get(package, "temporal_coverage"), "start", |a, b| a < b);
    let end = temporal_bound(get(package, "temporal_coverage"), "end", |a, b| a > b);
    SearchedDataset {
        id: text(get(package, "id")),
        identifier: text(get(package, "identifier")),
        title: text(get(package, "title")),
        dataset_type: dataset_type(package),
        description: text(get(package, "notes")),
        publishers: agents(get(package, "publisher")).unwrap_or_default(),
        themes: value_labels(get(package, "theme")).unwrap_or_default(),
        keywords: keywords(package),
        catalogue: None,
        modified_at: date(get(package, "modified")),
        created_at: date(get(package, "issued")),
        access_rights: value_label(get(package, "access_rights")),
        conforms_to: value_labels(get(package, "conforms_to")).unwrap_or_default(),
        number_of_unique_individuals: integer(get(package, "number_of_unique_individuals")),
        temporal_coverage: windows.unwrap_or_default(),
        temporal_coverage_start: start,
        temporal_coverage_end: end,
        records_count: None,
        distributions_count: Some(plain_resources(package).len() as i64),
        in_series_count: Some(distinct_series_references(package) as i64),
        is_series: Some(is_dataset_series(package)),
    }
}

type Instant = chrono::DateTime<chrono::FixedOffset>;

/// The earliest start or the latest end over all periods of the temporal coverage.
fn temporal_bound(value: V, key: &str, better: fn(&Instant, &Instant) -> bool) -> Option<String> {
    let list = match value? {
        Value::Array(list) => list,
        _ => return None,
    };
    let mut best: Option<Instant> = None;
    for window in list {
        if let Some(parsed) = text(get(window, key)).filter(|t| non_blank(t)).and_then(|t| parse_date(&t)) {
            if best.as_ref().is_none_or(|current| better(&parsed, current)) {
                best = Some(parsed);
            }
        }
    }
    best.map(|d| crate::lenient::format_date(&d))
}

// --- distributions ---------------------------------------------------------------------------------------------

fn checksum_value(resource: &Value) -> Option<String> {
    let hash = text(get(resource, "hash")).filter(|t| non_blank(t));
    hash.or_else(|| {
        list_of_objects(get(resource, "checksum"))
            .into_iter()
            .find_map(|checksum| text(get(checksum, "checksum_value")).filter(|t| non_blank(t)))
    })
}

fn checksum_algorithm(resource: &Value) -> Option<ValueLabel> {
    value_label(get(resource, "hash_algorithm")).or_else(|| {
        list_of_objects(get(resource, "checksum"))
            .into_iter()
            .find_map(|checksum| value_label(get(checksum, "algorithm")))
    })
}

fn list_of_objects(value: V) -> Vec<&Value> {
    match value {
        Some(Value::Array(list)) => list.iter().filter(|item| item.is_object()).collect(),
        Some(single @ Value::Object(map)) if !map.is_empty() => vec![single],
        _ => Vec::new(),
    }
}

pub fn distribution(resource: &Value) -> RetrievedDistribution {
    let access_url = texts(get(resource, "access_url"));
    let download_url = texts(get(resource, "download_url"));
    let rights_statements = rights(get(resource, "rights"));
    RetrievedDistribution {
        access_url: first(&access_url),
        access_urls: access_url,
        applicable_legislation: value_labels(get(resource, "applicable_legislation")).unwrap_or_default(),
        byte_size: integer(get(resource, "size")),
        checksum: checksum_value(resource),
        checksum_algorithm: checksum_algorithm(resource),
        compression_format: value_label(get(resource, "compress_format")),
        description: text(get(resource, "description")),
        documentation: texts(get(resource, "documentation")),
        download_url: first(&download_url),
        download_urls: download_url,
        has_policy: text(get(resource, "has_policy")),
        format: value_label(get(resource, "format")),
        languages: value_labels(get(resource, "language")).unwrap_or_default(),
        license: value_label(get(resource, "license")),
        conforms_to: value_labels(get(resource, "conforms_to")).unwrap_or_default(),
        media_type: value_label(get(resource, "mimetype")),
        modified_at: date(get(resource, "modified")),
        packaging_format: value_label(get(resource, "package_format")),
        created_at: date(get(resource, "issued")),
        retention_period: time_windows(get(resource, "retention_period")).unwrap_or_default(),
        rights: rights_statements.first().and_then(|r| r.label.clone()),
        rights_statements,
        status: value_label(get(resource, "status")),
        temporal_resolution: text(get(resource, "temporal_resolution")),
        title: text(get(resource, "name")),
        availability: text(get(resource, "availability")),
        id: text(get(resource, "id")),
        spatial_resolution_in_meters: float(get(resource, "spatial_resolution_in_meters")),
        access_service: access_services(get(resource, "access_services")).unwrap_or_default(),
    }
}

fn access_services(value: V) -> Option<Vec<RetrievedDistributionAccessServiceItem>> {
    let list = match value? {
        Value::Array(list) => list.iter().filter(|s| s.is_object()).collect::<Vec<_>>(),
        Value::Object(map) if map.is_empty() => Vec::new(),
        other @ Value::Object(_) => vec![other],
        _ => return None,
    };
    Some(
        list.into_iter()
            .map(|service| RetrievedDistributionAccessServiceItem {
                access_rights: value_label(get(service, "access_rights")),
                applicable_legislation: value_labels(get(service, "applicable_legislation")).unwrap_or_default(),
                conforms_to: value_labels(get(service, "conforms_to")).unwrap_or_default(),
                contact: contact_points(get(service, "contact")).unwrap_or_default(),
                creator: agents(get(service, "creator")).unwrap_or_default(),
                rights: texts(get(service, "rights")),
                description: text(get(service, "description")),
                documentation: texts(get(service, "documentation")),
                endpoint_description: text(get(service, "endpoint_description")),
                endpoint_url: texts(get(service, "endpoint_url")),
                format: value_labels(get(service, "format")).unwrap_or_default(),
                id: text(get(service, "identifier")),
                keywords: texts(get(service, "keyword")),
                landing_page: texts(get(service, "landing_page")),
                languages: value_labels(get(service, "language")).unwrap_or_default(),
                license: value_label(get(service, "license")),
                modified: date(get(service, "modified")),
                publisher: agents(get(service, "publisher")).unwrap_or_default(),
                serves_dataset: texts(get(service, "serves_dataset")),
                theme: value_labels(get(service, "theme")).unwrap_or_default(),
                title: text(get(service, "title")),
                hvd_category: value_labels(get(service, "hvd_category")).unwrap_or_default(),
            })
            .collect(),
    )
}

// --- variables --------------------------------------------------------------------------------------------------

/// The English text of a text per language, or else the first text that has a value.
fn translated_text(value: V) -> Option<String> {
    let map = match value? {
        Value::Object(map) => map,
        _ => return None,
    };
    if let Some(english) = map.get("en").and_then(Value::as_str).filter(|t| non_blank(t)) {
        return Some(english.to_string());
    }
    map.values().filter_map(Value::as_str).find(|t| non_blank(t)).map(str::to_string)
}

/// The text in the language of the request that CKAN resolved, or else the text per language.
fn resolved_text(item: &Value, plain: &str, translated: &str) -> Option<String> {
    let plain = text(get(item, plain)).filter(|t| non_blank(t));
    trim_to_none(plain.or_else(|| translated_text(get(item, translated))))
}

fn variables(value: V) -> Vec<VariableGroup> {
    let groups = match value {
        Some(Value::Array(list)) => list,
        _ => return Vec::new(),
    };
    groups.iter().filter(|g| g.is_object()).map(variable_group).collect()
}

fn objects(value: V) -> Vec<&Value> {
    match value {
        Some(Value::Array(list)) => list.iter().filter(|item| item.is_object()).collect(),
        _ => Vec::new(),
    }
}

fn variable_group(group: &Value) -> VariableGroup {
    VariableGroup {
        title: resolved_text(group, "title", "title_translated"),
        tables: objects(get(group, "tables")).into_iter().map(variable_table).collect(),
    }
}

fn variable_table(table: &Value) -> VariableTable {
    VariableTable {
        title: resolved_text(table, "title", "title_translated"),
        keyword: texts(get(table, "keyword")),
        url: text(get(table, "url")),
        columns: objects(get(table, "columns")).into_iter().map(variable_column).collect(),
    }
}

fn variable_column(column: &Value) -> VariableColumn {
    VariableColumn {
        name: text(get(column, "name")),
        title: resolved_text(column, "title", "title_translated"),
        description: resolved_text(column, "description", "description_translated"),
        datatype: text(get(column, "datatype")),
        property_url: text(get(column, "property_url")),
    }
}

// --- series ----------------------------------------------------------------------------------------------------

/// The geographical coverage of a series: the spatial coverage entries, or else the spatial URI.
fn geographical_coverage(package: &Value) -> Vec<ValueLabel> {
    let from_coverage: Vec<ValueLabel> = list_of_objects(get(package, "spatial_coverage"))
        .into_iter()
        .filter_map(|coverage| {
            let uri = crate::lenient::ckan_value_label(get(coverage, "uri"));
            let plain = text(get(coverage, "text"));
            let (value, label) = match &uri {
                Some(u) => (u.name.clone(), u.display_name.clone()),
                None => (plain.clone(), plain),
            };
            if value.as_deref().is_some_and(non_blank) || label.as_deref().is_some_and(non_blank) {
                Some(ValueLabel { value, label, count: None })
            } else {
                None
            }
        })
        .collect();
    if !from_coverage.is_empty() {
        return from_coverage;
    }
    value_label(get(package, "spatial_uri")).into_iter().collect()
}

/// A dataset series as it is shown inside a dataset.
pub fn dataset_series(package: &Value) -> DatasetSeries {
    DatasetSeries {
        id: text(get(package, "id")),
        identifier: text(get(package, "identifier")),
        title: text(get(package, "title")),
        description: text(get(package, "notes")),
        applicable_legislation: value_labels(get(package, "applicable_legislation")).unwrap_or_default(),
        contacts: contact_points(get(package, "contact")).unwrap_or_default(),
        frequency: value_label(get(package, "frequency")),
        spatial: geographical_coverage(package),
        modified: date(get(package, "modified")),
        publishers: agents(get(package, "publisher")).unwrap_or_default(),
        issued: date(get(package, "issued")),
        temporal_coverage: time_windows(get(package, "temporal_coverage")).unwrap_or_default(),
    }
}

/// A series that CKAN cannot show: the reference itself stands for it.
pub fn fallback_series(reference: &str) -> DatasetSeries {
    DatasetSeries {
        id: Some(reference.to_string()),
        identifier: Some(reference.to_string()),
        title: Some(reference.to_string()),
        ..Default::default()
    }
}

/// The series references of a package that name a series.
pub fn series_references(package: &Value) -> Vec<String> {
    texts(get(package, "in_series"))
        .unwrap_or_default()
        .into_iter()
        .filter(|reference| non_blank(reference))
        .collect()
}

// --- the retrieved dataset ------------------------------------------------------------------------------------

fn qualified_relations(value: V) -> Option<Vec<RetrievedDatasetQualifiedRelationItem>> {
    value?;
    Some(
        list_of_objects(value)
            .into_iter()
            .map(|item| {
                let relation = texts(get(item, "relation"));
                RetrievedDatasetQualifiedRelationItem {
                    relation: first(&relation),
                    relations: relation,
                    role: first_value_label(get(item, "role")),
                    roles: value_labels(get(item, "role")).unwrap_or_default(),
                }
            })
            .collect(),
    )
}

fn provenance_activities(value: V) -> Option<Vec<RetrievedDatasetProvenanceActivityItem>> {
    value?;
    Some(
        list_of_objects(value)
            .into_iter()
            .map(|item| RetrievedDatasetProvenanceActivityItem {
                dct_type: text(get(item, "dct_type")),
                label: text(get(item, "label")),
                see_also: text(get(item, "seeAlso")),
                started_at_time: text(get(item, "startedAtTime")),
                was_associated_with: agents(get(item, "wasAssociatedWith")).unwrap_or_default(),
            })
            .collect(),
    )
}

fn quality_annotations(value: V) -> Option<Vec<RetrievedDatasetQualityAnnotationItem>> {
    value?;
    Some(
        list_of_objects(value)
            .into_iter()
            .map(|item| RetrievedDatasetQualityAnnotationItem {
                body: value_label(get(item, "body")),
                motivated_by: value_label(get(item, "motivated_by")),
                target: text(get(item, "target")),
            })
            .collect(),
    )
}

fn qualified_attributions(value: V) -> Option<Vec<QualifiedAttribution>> {
    value?;
    Some(
        list_of_objects(value)
            .into_iter()
            .map(|item| QualifiedAttribution {
                role: first_value_label(get(item, "role")),
                roles: value_labels(get(item, "role")).unwrap_or_default(),
                agent: agents(get(item, "agent")).unwrap_or_default(),
            })
            .collect(),
    )
}

fn relationship_entries(value: V) -> Option<Vec<DatasetRelationEntry>> {
    value?;
    Some(
        list_of_objects(value)
            .into_iter()
            .map(|item| DatasetRelationEntry { relation: text(get(item, "relation")), target: text(get(item, "target")) })
            .collect(),
    )
}

fn dictionary_entries(value: V) -> Option<Vec<DatasetDictionaryEntry>> {
    value?;
    Some(
        list_of_objects(value)
            .into_iter()
            .map(|item| DatasetDictionaryEntry {
                name: text(get(item, "name")),
                r#type: text(get(item, "type")),
                description: text(get(item, "description")),
            })
            .collect(),
    )
}

/// The dataset of the API, without its help texts and series: those need more calls to CKAN.
pub fn retrieved_dataset(package: &Value) -> RetrievedDataset {
    let url = texts(get(package, "url"));
    let dcat_types = value_labels(get(package, "dcat_type"));
    RetrievedDataset {
        id: text(get(package, "id")),
        identifier: text(get(package, "identifier")),
        title: text(get(package, "title")),
        is_series: Some(is_dataset_series(package)),
        description: text(get(package, "notes")),
        help_text: None,
        version: text(get(package, "version")),
        owner_org: text(get(package, "owner_org")),
        themes: value_labels(get(package, "theme")).unwrap_or_default(),
        contacts: contact_points(get(package, "contact")).unwrap_or_default(),
        dataset_relationships: relationship_entries(get(package, "datasetRelationships")).unwrap_or_default(),
        data_dictionary: dictionary_entries(get(package, "dataDictionary")).unwrap_or_default(),
        catalogue: None,
        created_at: date(get(package, "issued")),
        modified_at: date(get(package, "modified")),
        url: first(&url),
        urls: url,
        languages: value_labels(get(package, "language")).unwrap_or_default(),
        creators: agents(get(package, "creator")).unwrap_or_default(),
        publishers: agents(get(package, "publisher")).unwrap_or_default(),
        has_versions: value_labels(get(package, "has_version")).unwrap_or_default(),
        access_rights: value_label(get(package, "access_rights")),
        status: value_label(get(package, "dataset_status")),
        conforms_to: value_labels(get(package, "conforms_to")).unwrap_or_default(),
        keywords: keywords(package),
        provenance: text(get(package, "provenance")),
        spatial: value_label(get(package, "spatial_uri")),
        distributions: plain_resources(package).into_iter().map(distribution).collect(),
        dcat_type: first_value_label(get(package, "dcat_type")),
        dcat_types: dcat_types.unwrap_or_default(),
        publisher_coverage: texts(get(package, "publisher_coverage")),
        trusted_data_holder: boolean(get(package, "trusted_data_holder")),
        hdab: agents(get(package, "hdab")).unwrap_or_default(),
        alternative_title: texts(get(package, "alternative_title")),
        has_structured_data: boolean(get(package, "has_structured_data")),
        related_resource: texts(get(package, "related_resource")),
        source: texts(get(package, "source")),
        custodian: agents(get(package, "custodian")).unwrap_or_default(),
        hdab_coordinator: agents(get(package, "hdab_coordinator")).unwrap_or_default(),
        variables: variables(get(package, "variables")),
        spatial_coverage: spatial_coverage(get(package, "spatial_coverage")).unwrap_or_default(),
        spatial_resolution_in_meters: float(get(package, "spatial_resolution_in_meters")),
        temporal_coverage: time_windows(get(package, "temporal_coverage")).unwrap_or_default(),
        temporal_resolution: text(get(package, "temporal_resolution")),
        population_coverage: text(get(package, "population_coverage")),
        retention_period: time_windows(get(package, "retention_period")).unwrap_or_default(),
        purpose: value_labels(get(package, "purpose")).unwrap_or_default(),
        legal_basis: value_labels(get(package, "legal_basis")).unwrap_or_default(),
        applicable_legislation: value_labels(get(package, "applicable_legislation")).unwrap_or_default(),
        health_theme: value_labels(get(package, "health_theme")).unwrap_or_default(),
        health_category: value_labels(get(package, "health_category")).unwrap_or_default(),
        max_typical_age: integer(get(package, "max_typical_age")),
        min_typical_age: integer(get(package, "min_typical_age")),
        number_of_records: integer(get(package, "number_of_records")),
        number_of_unique_individuals: integer(get(package, "number_of_unique_individuals")),
        analytics: resources_listed_in(package, "analytics"),
        samples: resources_listed_in(package, "sample"),
        code_values: value_labels(get(package, "code_values")).unwrap_or_default(),
        coding_system: value_labels(get(package, "coding_system")).unwrap_or_default(),
        alternate_identifier: texts(get(package, "alternate_identifier")),
        version_notes: text(get(package, "version_notes")),
        qualified_relation: qualified_relations(get(package, "qualified_relation")).unwrap_or_default(),
        personal_data: value_labels(get(package, "personal_data")).unwrap_or_default(),
        homepage: text(get(package, "homepage")),
        uri: text(get(package, "uri")),
        documentation: texts(get(package, "documentation")),
        frequency: value_label(get(package, "frequency")),
        in_series: Vec::new(),
        is_referenced_by: texts(get(package, "is_referenced_by")),
        provenance_activity: provenance_activities(get(package, "was_generated_by")).unwrap_or_default(),
        quality_annotation: quality_annotations(get(package, "quality_annotation")).unwrap_or_default(),
        qualified_attribution: qualified_attributions(get(package, "qualified_attribution")).unwrap_or_default(),
    }
}

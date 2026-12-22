// SPDX-License-Identifier: Apache-2.0
//! The help texts of a dataset: CKAN holds them in the schema, per field; the API shows them per property of
//! the dataset it returns.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::ckan::Ckan;
use crate::model::{HelpText, HelpTextLink};

/// The scheming field of a dataset and the properties of the API it is shown for.
const DATASET_FIELDS: &[(&str, &[&str])] = &[
    ("title_translated", &["title"]),
    ("notes_translated", &["description"]),
    ("tags_translated", &["keywords"]),
    ("contact", &["contacts"]),
    ("creator", &["creators"]),
    ("publisher", &["publishers"]),
    ("owner_org", &["ownerOrg"]),
    ("url", &["url"]),
    ("issued", &["createdAt"]),
    ("modified", &["modifiedAt"]),
    ("version", &["version"]),
    ("version_notes", &["versionNotes"]),
    ("identifier", &["identifier"]),
    ("frequency", &["frequency"]),
    ("provenance", &["provenance"]),
    ("dcat_type", &["dcatType"]),
    ("status", &["status"]),
    ("dataset_status", &["status"]),
    ("temporal_coverage", &["temporalCoverage"]),
    ("temporal_resolution", &["temporalResolution"]),
    ("spatial_coverage", &["spatialCoverage"]),
    ("access_rights", &["accessRights"]),
    ("alternate_identifier", &["alternateIdentifier"]),
    ("theme", &["themes"]),
    ("language", &["languages"]),
    ("documentation", &["documentation"]),
    ("conforms_to", &["conformsTo"]),
    ("is_referenced_by", &["isReferencedBy"]),
    ("distribution", &["distributions"]),
    ("sample", &["samples"]),
    ("analytics", &["analytics"]),
    ("applicable_legislation", &["applicableLegislation"]),
    ("has_version", &["hasVersions"]),
    ("code_values", &["codeValues"]),
    ("coding_system", &["codingSystem"]),
    ("purpose", &["purpose"]),
    ("health_theme", &["healthTheme"]),
    ("has_topic", &["hasTopic"]),
    ("measurement_technique", &["measurementTechnique"]),
    ("anatomical_location_covered", &["anatomicalLocationCovered"]),
    ("health_condition_of_interest", &["healthConditionOfInterest"]),
    ("legal_basis", &["legalBasis"]),
    ("min_typical_age", &["minTypicalAge"]),
    ("max_typical_age", &["maxTypicalAge"]),
    ("number_of_records", &["numberOfRecords"]),
    ("number_of_unique_individuals", &["numberOfUniqueIndividuals"]),
    ("personal_data", &["personalData"]),
    ("population_coverage", &["populationCoverage"]),
    ("retention_period", &["retentionPeriod"]),
    ("qualified_relation", &["qualifiedRelation"]),
    ("was_generated_by", &["provenanceActivity"]),
    ("qualified_attribution", &["qualifiedAttribution"]),
    ("quality_annotation", &["qualityAnnotation"]),
    ("uri", &["uri"]),
    ("in_series", &["inSeries"]),
    ("resource_fields.name_translated", &["distributions.title", "samples.title", "analytics.title"]),
    (
        "resource_fields.description_translated",
        &["distributions.description", "samples.description", "analytics.description"],
    ),
    ("resource_fields.format", &["distributions.format", "samples.format", "analytics.format"]),
    ("resource_fields.download_url", &["distributions.downloadUrl", "samples.downloadUrl", "analytics.downloadUrl"]),
    // Access services are only exposed for distributions in the Discovery API.
    ("resource_fields.access_services", &["distributions.accessService"]),
    ("resource_fields.access_services.title", &["distributions.accessService.title"]),
    ("resource_fields.access_services.description", &["distributions.accessService.description"]),
];

/// The scheming field of a dataset series and the property of the series inside a dataset it is shown for.
const SERIES_FIELDS: &[(&str, &[&str])] = &[
    ("title_translated", &["inSeries.title"]),
    ("notes_translated", &["inSeries.description"]),
    ("frequency", &["inSeries.frequency"]),
    ("temporal_coverage", &["inSeries.temporalCoverage"]),
    ("applicable_legislation", &["inSeries.applicableLegislation"]),
    ("contact", &["inSeries.contacts"]),
    ("publisher", &["inSeries.publishers"]),
    ("issued", &["inSeries.issued"]),
    ("modified", &["inSeries.modified"]),
    ("spatial_coverage", &["inSeries.spatial"]),
];

/// Every property of the API a help text can be shown for, for a dataset and for the series it is in.
pub fn property_keys() -> Vec<&'static str> {
    let mut keys: Vec<&'static str> =
        DATASET_FIELDS.iter().chain(SERIES_FIELDS).flat_map(|(_, properties)| properties.iter().copied()).collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

fn normalize_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A help text without links: CKAN knows no links, but the field is always there.
pub fn text_only(text: String) -> HelpText {
    HelpText { text: Some(text), link: Some(HelpTextLink { label: Some(Vec::new()), value: Some(Vec::new()) }) }
}

async fn help_texts_of(
    ckan: &Ckan,
    language: Option<&str>,
    dataset_type: &str,
    fields: &[(&str, &[&str])],
) -> BTreeMap<String, String> {
    let keys: Vec<&str> = fields.iter().map(|(key, _)| *key).collect();
    let answer = match ckan.dataset_help_texts(language, dataset_type, &keys).await {
        Ok(answer) => answer,
        Err(error) => {
            tracing::warn!("Could not retrieve the CKAN help texts of {dataset_type}: {error}");
            return BTreeMap::new();
        }
    };
    let mut mapped = BTreeMap::new();
    if let Value::Object(texts) = answer {
        for (field, help) in texts {
            let Some(properties) = fields.iter().find(|(key, _)| *key == field).map(|(_, p)| *p) else { continue };
            let Some(help) = help.as_str().map(normalize_space).filter(|h| !h.is_empty()) else { continue };
            for property in properties {
                mapped.insert((*property).to_string(), help.clone());
            }
        }
    }
    mapped
}

/// The help texts to show with a dataset: those of its own type, and those of the series it is in.
pub async fn dataset_help_texts(
    ckan: &Ckan,
    language: Option<&str>,
    dataset_type: &str,
    in_series: bool,
) -> BTreeMap<String, HelpText> {
    let mut texts = help_texts_of(ckan, language, dataset_type, DATASET_FIELDS).await;
    if in_series {
        texts.extend(help_texts_of(ckan, language, "dataset_series", SERIES_FIELDS).await);
    }
    texts.into_iter().map(|(property, text)| (property, text_only(text))).collect()
}

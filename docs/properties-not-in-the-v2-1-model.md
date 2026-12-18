# Properties that leave the API with the Health-RI v2.1 model

The Java discovery service reads CKAN fields of three metadata profiles (`gdi_current`, `healthdcat_r8` and the
Health-RI v2.1 model). This service reads CKAN with the `health_ri_v2_1` profile only. This list holds every
property of the API that is filled from a CKAN field **outside the `health_ri_v2_1` schema**. None of them can have
a value on a v2.1 catalogue. On the 98 records of the test catalogue none has one.

Status: **proposal, not yet applied.** Today the service still returns them (always empty), so its output equals that
of the Java service. Say which to keep and which to remove.

How this was made: the schema of the test stack (`scheming_dataset_schema_show` for `dataset` and `dataset_series`)
against every CKAN key the mapping reads (`src/dataset.rs`, `src/lenient.rs`), and the populated properties of all
98 records.

## Dataset (`GET /datasets/{id}`)

| API property | CKAN field read | In v2.1? | Proposal |
|---|---|---|---|
| `hdab` | `hdab` | no (R8) | remove |
| `hdabCoordinator` | `hdab_coordinator` | no (R8) | remove |
| `custodian` | `custodian` | no (R8) | remove |
| `trustedDataHolder` | `trusted_data_holder` | no (R8) | remove |
| `healthCategory` | `health_category` | no (R8); v2.1 has `health_theme` | remove |
| `publisherCoverage` | `publisher_coverage` | no (R8) | remove |
| `hasStructuredData` | `has_structured_data` | no (R8) | remove |
| `relatedResource` | `related_resource` | no (R8); v2.1 has `documentation`, `is_referenced_by` | remove |
| `spatialResolutionInMeters` | `spatial_resolution_in_meters` | no (R8) | remove |
| `spatial` | `spatial_uri` | no; v2.1 has `spatial_coverage` (= `spatialCoverage`) | remove |
| `homepage` | `homepage` | no; v2.1 has `uri` and `url` | remove |
| `datasetRelationships` | `datasetRelationships` | no (gdi_current); v2.1 has `qualified_relation` | remove |
| `dataDictionary` | `dataDictionary` | no (gdi_current); v2.1 has `variables` | remove |
| `catalogue` | none: the Java service sets it only for Beacon results | n/a | remove |

## Distribution

| API property | CKAN field read | In v2.1? | Proposal |
|---|---|---|---|
| `hasPolicy` | `has_policy` | no | remove |
| `spatialResolutionInMeters` | `spatial_resolution_in_meters` | no | remove |

## Agent (publishers, creators)

The v2.1 agent has: `name`, `name_translated`, `email`, `identifier`, `uri`, `url`, `type`, `country`,
`publisher_note`, `publisher_type`.

| API property | In v2.1? | Proposal |
|---|---|---|
| `telephone` | no | remove |
| `openingHours`, `specialOpeningHours` | no | remove |
| `homepage` | no | remove |
| `actedOnBehalfOf` | no | remove |
| `spatial` | no (the Java service never fills it either) | remove |

## Stays, but with another shape in v2.1

The Java service crashes on these three (HTTP 500) or cannot read them. They need the additive step, not a removal.

| API property | CKAN field | v2.1 shape |
|---|---|---|
| `alternateIdentifier` | `alternate_identifier` | list of `{notation, schema_agency}` |
| `provenance` | `provenance` | list of `{label_translated}` |
| `provenanceActivity[].dctType` | `was_generated_by[].dct_type` | a list |

## In v2.1, not in the API yet (to add)

`has_topic`, `measurement_technique`, `anatomical_location_covered`, `health_condition_of_interest`; the `uri` of a
contact point; the second and further contact URLs.

## Not touched

Search and filters: the filters on offer are those of the Java service; every one has a facet in a v2.1 catalogue.
The set is configurable (`DATASETS_FILTERS`, `DATASETS_FILTER_GROUPS`), so the v2.1 fields can become filters
without a code change.

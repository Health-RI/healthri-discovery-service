# Properties that leave the API with the Health-RI v2.1 model

The Java discovery service reads CKAN fields of three metadata profiles (`gdi_current`, `healthdcat_r8` and the
Health-RI v2.1 model). This service reads CKAN with the `health_ri_v2_1` profile only. This list holds every
property of the API that is filled from a CKAN field **outside the `health_ri_v2_1` schema**. None of them can have
a value on a v2.1 catalogue. On the 98 records of the test catalogue none has one.

Status: **applied.** The properties below are removed from the contract (`openapi/discovery.yaml`) and the service.
Two groups were found after the first version of this list and removed with it: the activity properties of
`provenanceActivity` (`label`, `seeAlso`, `startedAtTime`, `wasAssociatedWith`, not in the v2.1 `was_generated_by`),
and `catalogue` of a search result. Against the Java service the output now differs only by these removals and by the
additions at the end.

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

## Reshaped for v2.1

The Java service answers HTTP 500 on these three; this one reads them.

| API property | CKAN field | Shape in the API |
|---|---|---|
| `alternateIdentifier` | `alternate_identifier` | list of `{notation, schemaAgency}` (was a list of texts) |
| `provenance` | `provenance` | list of texts, the label of each statement in the language of the request, else English (was a text) |
| `provenanceActivity[].dctType` | `was_generated_by[].dct_type` | list of `{value, label}` (was `dct_type`, a text) |

## Added for v2.1

`hasTopic`, `measurementTechnique`, `anatomicalLocationCovered`, `healthConditionOfInterest` (lists of
`{value, label}`, each with its help text); `uri` of a contact point, of a distribution, of an access service and of a
qualified relation; `alternateIdentifier` of an access service. The help text of `status` now also comes from
`dataset_status`.

The harvester gives some nodes an `internalURI:…` URI. The service shows a URI as CKAN holds it.
The second contact URL is lost in CKAN (ckanext-dcat), not in this service.

## Not touched

Search and filters: the filters on offer are those of the Java service; every one has a facet in a v2.1 catalogue.
The set is configurable (`DATASETS_FILTERS`, `DATASETS_FILTER_GROUPS`), so the v2.1 fields can become filters
without a code change.

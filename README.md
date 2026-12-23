# healthri-discovery-service

The dataset discovery service of the Health-RI catalogue. It sits between the user portal and
[CKAN](https://ckan.org): the portal searches and shows datasets through this API, and the service asks CKAN's action
API for them. It reads only; it has no database of its own.

It is a Rust implementation of the API of the
[GDI User Portal dataset discovery service](https://github.com/GenomicDataInfrastructure/gdi-userportal-dataset-discovery-service),
with the same JSON for a dataset, a search and the filters, for a catalogue on the **Health-RI metadata model v2.1**
(CKAN profile `health_ri_v2_1`). It differs in three ways:

- **CKAN only.** No Beacon, no genomic variant search, no LS-AAI visas.
- **Properties outside the v2.1 model are gone** (`hdab`, `custodian`, `healthCategory`, an agent's `telephone`, …) and
  the v2.1 properties are there (`hasTopic`, `measurementTechnique`, `anatomicalLocationCovered`,
  `healthConditionOfInterest`, the `uri` of contacts and distributions, …). The Java service answers HTTP 500 on a v2.1
  dataset. The full list is in [docs/properties-not-in-the-v2-1-model.md](docs/properties-not-in-the-v2-1-model.md).
- **Malformed search JSON is a 400**, not a 500.

The contract is [openapi/discovery.yaml](openapi/discovery.yaml).

## API

| | |
|---|---|
| `POST /api/v1/datasets/search` | Search: free text (fuzzy, `edismax`), facets, sort, paging. Answers the count, the datasets and the filters of the result. |
| `GET /api/v1/datasets/{id}` | One dataset, with its help texts and the series it is in. |
| `GET /api/v1/datasets/{id}.{jsonld,rdf,ttl}` | The dataset as CKAN serializes it, as an attachment. The `Authorization` header of the caller is passed on to CKAN. |
| `GET /api/v1/filters` | The filters on offer, in groups, with ranges and help texts. |
| `GET /api/v1/filters/{key}/values` | Every value of one filter, with its count. |
| `GET /health` | `{"status":"UP"}`. Does not ask CKAN. |

`Accept-Language` picks the language of the translatable values (title, description, labels, help texts). Without it
`DEFAULT_ACCEPT_LANGUAGE` is used.

The service does not validate tokens. Only the export passes `Authorization` on, so that CKAN decides what the caller
may see.

Errors have one shape, `{"title": …, "status": …, "detail": …}`:

| status | title | when |
|---|---|---|
| 400 | `Invalid Facet` | a facet that cannot be searched on, such as a temporal coverage that ends before it starts |
| 400 | `Not expected argument` | an unknown export format, a body that is not JSON |
| 404 | `Dataset Not Found` | CKAN does not know the dataset |
| 500 | `Not expected exception` | CKAN did not answer, or answered with an error |

### Markdown

Descriptions are Markdown and are handed on exactly as CKAN holds them: `description` of a dataset, a series, a
distribution, an access service and a variable column, `endpointDescription`, `versionNotes`, `populationCoverage`
and the `label` of a `provenance` statement. Line breaks, lists, tables, code (also indented) and links are kept, and
nothing is stripped, escaped or sanitised; **the client renders the Markdown and must sanitise the HTML it produces.**
Titles, labels and help texts are plain text. Help texts have their white space collapsed.

## Configuration

Environment variables.

| variable | default | meaning |
|---|---|---|
| `CKAN_URL` | `http://localhost:5000` | base URL of CKAN |
| `PORT` | `8080` | port to listen on |
| `DEFAULT_ACCEPT_LANGUAGE` | `en-GB` | language when a request names none |
| `CORS_ORIGINS` | `http://localhost:3000` | allowed origins, comma separated, each as the browser sends it (`https://host`, a closing slash is ignored). The service answers the preflight itself, and allows the headers `accept`, `authorization`, `content-type`, `x-requested-with`, `traceparent`, `tracestate` and `x-request-id`; `x-request-id` is exposed to the browser. A proxy in front (API Management, an ingress) must not add CORS headers of its own, or the browser sees two |
| `CKAN_TIMEOUT_SECONDS` | `30` | timeout of a call to CKAN |
| `SEARCH_QUERY_FIELDS` | the weights below | the fields of the free text search and their weights (Solr `qf`): `field^weight` separated by spaces. `ckan` leaves them to CKAN. A value that is not a list of those is logged and the default is used |
| `SEARCH_PHRASE_FIELDS` | twice the weights of the title, keywords, description and terms (below) | the fields a phrase is boosted in: `field^weight` separated by spaces. `none` turns the boost off |
| `HELPTEXT_FILTERS_SOURCE` | not set: CKAN | a YAML file (path or URL) with the help texts of the filters, see below |
| `HELPTEXT_DATASET_SOURCE` | not set: CKAN | a YAML file (path or URL) with the help texts of the properties of a dataset |
| `HELPTEXT_CACHE_TTL_SECONDS` | `300` | how long a YAML file is used before it is read again |
| `DATASETS_FILTERS` | the facets of the filters of the groups | the facets asked of CKAN. Leave it unset: it follows `DATASETS_FILTER_GROUPS` |
| `DATASETS_FILTER_GROUPS` | the groups `GENERAL` and `MORE` of the property list, see below | JSON: the filters, their type, their group and their order, see below |
| `DATASETS_NO_GROUP_KEY` | `NO_GROUP` | the group of a filter that is in no group |
| `DATASETS_STATS_ENABLED` | `true` | ask CKAN for the min and max of the `statsField`s of the filters |
| `RUST_LOG` | `info` | log level |
| `LOG_FORMAT` | `json` | `json` (one JSON object per line, the fields at the top level) or `text` for development |
| `LOG_CLIENT_IP_MODE` | `truncate` | how a client address is logged: `truncate` (IPv4 /24, IPv6 /48), `full` or `none` |
| `TRUSTED_PROXY_COUNT` | `1` | the number of proxies in front of the service that append to `X-Forwarded-For` (the Container Apps ingress is one); `0` ignores the header and logs the address of the connection |
| `OTLP_EXPORT_ENABLED` | `false` | export traces over OTLP/gRPC, see [Logging and telemetry](#logging-and-telemetry) |
| `OTEL_SERVICE_NAME` | `catalog-discovery` | the `service.name` of the exported traces |

### Weights of the free text search

The free text is searched in these fields, with these weights. These are the properties of the dataset that the property
list of the Health-RI model 2.1.0 marks as searchable. **The catch-all field `text` is not searched**: what is not in
this list (a distribution, an access service, a dataset series, an access right) is not found by the free text.

| Property | Solr field | Weight |
|---|---|---|
| Title | `title`, `search_title_translated` | 10 |
| Health condition of interest | `search_health_condition_of_interest` | 10 |
| Keywords | `search_tags_translated` | 8 |
| Domain of the data | `search_has_topic` | 8 |
| Anatomical location covered | `search_anatomical_location_covered` | 7 |
| Measurement technique | `search_measurement_technique` | 7 |
| Description | `notes`, `search_notes_translated` | 5 |
| Theme | `search_theme` | 4 |
| Publisher (name, translated name, type, identifier) | `search_publisher` | 2 |
| Alternative title, code values, coding system, health theme, identifier | `search_alternative_title`, `search_code_values`, `search_coding_system`, `search_health_theme`, `search_identifier` | 1 |
| Dataset series (the title) | `search_in_series` | 1 |
| Creator, contact point, qualified attribution agent (name, translated name, identifier) | `search_creator`, `search_contact`, `search_qualified_attribution` | 1 |
| Provenance statement | `search_provenance` | 1 |

The `search_*` fields exist because the CKAN extension indexes them (a property that says `solr: {search: true}` in the
schema gets one): the property's text in every language and, for a term such as a SNOMED concept, its labels in every
language, so a Dutch word finds a dataset whatever the language of the request. The labels of terms that have none come
from a CSV file (`ckan gdi-userportal translations import`, in the extension's README). **Deploy the CKAN extension first, and rebuild the index (`ckan search-index rebuild`) before this service takes over: a dataset that was not indexed again has none of the `search_*` fields, and without `text` it is not found.** The fields are added to the Solr core when CKAN starts; a service that asks for
fields the core does not have gets an error from Solr (`undefined field`), so a search fails until CKAN has run. Datasets
are only findable through a `search_*` field after they have been indexed again. To run against a CKAN without them set
`SEARCH_QUERY_FIELDS=ckan`, or list the fields it has.

`DATASETS_FILTER_GROUPS` sets which filters there are, their type, their group and their order:

```json
[{"key": "GENERAL", "filters": [
  {"key": "theme"},
  {"key": "modified", "type": "DATETIME"},
  {"key": "number_of_records", "type": "NUMBER"},
  {"key": "typical_age", "type": "NUMBER", "rangeComposite": ["min_typical_age", "max_typical_age"]}
]},
{"key": "MORE", "filters": [
  {"key": "temporal_coverage", "type": "DATETIME", "statsField": "temporal_coverage_range"}
]}]
```

`type` is `DROPDOWN` (default), `DATETIME` or `NUMBER`. `statsField` is the Solr field to take the min and max of the range
from. `rangeComposite` merges the facets that make up one range. The facets asked of CKAN are those of the filters here,
unless `DATASETS_FILTERS` is set; then a facet has to be in that list to be asked of CKAN.

Setting the variable replaces the default groups as a whole: list every filter, not just the change.
A value that is not valid JSON is logged and the default groups are used.

**Order.** The filters come back in the order of the groups, group after group and, in a group, in the order of the list,
whatever the order CKAN answers in. A range that comes from stats (`temporal_coverage`) has no facet and sits where it is
listed. A filter that CKAN returns and no group lists comes last, in the group `DATASETS_NO_GROUP_KEY`. To add, remove or
reorder a filter, change the list and restart the service; no release is needed. A new filter needs a field that Solr
indexes as a facet.

**Labels.** The title of a filter is the title CKAN gives its facet, in the language of the request: a `term_translation`
row of CKAN keyed by the name of the Solr field (`has_topic`, `typical_age`, ...); the title of a range that comes from
stats is the `label` CKAN gives the stats field. Those are the only labels the defaults use. A filter without such a row has
no label. The groups can still carry a literal `"label"` per filter, used only when CKAN gives none; do not use it for
filters that have a translation.

The default groups are the filters of the property list of the Health-RI model 2.1.0. `GENERAL` is the panel that is always
open, `MORE` is "more filters":

| Group | Filters |
|---|---|
| `GENERAL` | domain of the data, health condition of interest, health theme, anatomical location, measurement technique, access rights, language, code values, coding system, publisher, release date (`issued`), number of records, age range (`typical_age`, from `min_typical_age` and `max_typical_age`) |
| `MORE` | theme, keywords, dataset series, last modified, temporal coverage, number of unique individuals, frequency, dataset status, applicable legislation, conforms to, is referenced by, legal basis, purpose, personal data, temporal resolution, dataset type, other identifier, type of the creator, type of the publisher, name and role of the other responsible organisation, type of the activity |

**Values of one filter are alternatives, filters are cumulative.** Ticking two values of one filter gives the datasets that
have either; a second filter narrows that. The `operator` of the request is not used for this: the portal sends `AND` as soon
as there is a text and a facet, which in the Java service made two ticked values of one filter narrow the result.

**Ranges** (`DATETIME`, `NUMBER`) offer the operators `=`, `>`, `<`, `>=`, `<=` and the lowest and highest value of the
datasets of the search, as the Java service does. Nothing is cut off: one extreme value (a temporal coverage that ends in
2032) widens the range. A dataset without a value is not in the result once a bound is set. The age range keeps the datasets
whose typical age overlaps the range asked; the temporal coverage those whose period intersects it.

CKAN must offer `enhanced_package_show`, `enhanced_package_search`, `gdi_dataset_help_texts_show` and
`gdi_filter_help_texts_show` (ckanext-gdi-userportal). Without the help-text actions the service still works; it logs
a warning and leaves the help texts out.

### Filter values with one label

Sources name one thing with the IRIs of different vocabularies: the English of the Library of Congress and of the EU
authority list are two values of the `language` facet, both labelled "English". The service offers the values of a
filter that carry the same label as one value (in `/filters`, `/filters/{key}/values` and the filters of a search).

- The `value` of the merged entry holds all the IRIs, separated by a space; a client sends it back unchanged, and the
  search reads it as any of the IRIs (`language:("a" OR "b")`).
- The count is the number of datasets that have any of the IRIs, within the search that was asked: one extra count
  request to CKAN per merged value. If it fails, the entry keeps the sum of its parts.
- It is done per filter, never across filters. Only values that are IRIs and have a label of their own merge; a value
  without a label (CKAN shows the IRI) or a keyword that is its own label stays as it is. The labels come from CKAN
  in the language of the request.

## Logging and telemetry

One JSON line per request (`event` is `http.request`, target `access_log`), logged at INFO, at WARN for a 4xx and at
ERROR for a 5xx:

| field | value |
|---|---|
| `request_id` | `X-Request-Id` of the request when it is short and made of safe characters, else a generated one; it is also in the `X-Request-Id` of the response |
| `trace_id` | the trace of the request, see below |
| `method`, `route`, `status`, `latency_ms`, `bytes` | the route is the matched pattern (`/api/v1/datasets/{id_and_format}`), `unmatched` for an unknown path; never the path or the query string |
| `client_ip` | the client address, shortened by `LOG_CLIENT_IP_MODE` (client addresses are personal data) |
| `user_agent`, `origin`, `accept_language` | the headers, cut at 256 characters |
| `has_authorization` | `true` when the request has an `Authorization` header; the header is never logged |
| `error` | of a failed request: what went wrong, cut at 200 characters, credentials in URLs left out. A failed request is still one line |
| `query_len`, `query_hash` | of a search: the length of the free text and the first 8 bytes of the SHA-256 of the text trimmed and in lower case, so the same search has the same hash; the text is never logged |

The client address is the entry of `X-Forwarded-For` that the first proxy you do not trust added: with
`TRUSTED_PROXY_COUNT=1` the last entry, with 2 the one before it. What a client puts in front of that is not believed.
When the header is missing or too short, the address of the connection is used.

Every call to CKAN carries the `X-Request-Id` of the request and a `traceparent`: the trace of the caller when it
sent a valid one, else a new trace.

With `OTLP_EXPORT_ENABLED=true` a span per request is exported over OTLP/gRPC, with the same attributes and the trace
of the caller as its parent, and the `traceparent` sent to CKAN is the one of that span. The endpoint is
`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, else `OTEL_EXPORTER_OTLP_ENDPOINT`, else `CONTAINERAPP_OTEL_TRACING_GRPC_ENDPOINT`
(which the Container Apps OpenTelemetry agent sets, and which only takes gRPC). Without an endpoint nothing is exported.

## Run

```sh
CKAN_URL=http://localhost:5500 cargo run --release
curl localhost:8080/health
```

With Docker (the image is about 10 MB, runs as a non-root user and has a health check):

```sh
docker build -t healthri-discovery-service .
docker run --rm -p 8080:8080 -e CKAN_URL=http://host.docker.internal:5500 healthri-discovery-service
```

The image holds one file: a static (musl) binary on `scratch`. It has no operating system, no shell and no packages,
so there is nothing for a vulnerability scanner to find but the Rust dependencies, which Dependabot watches. The build
fails if the binary turns out to be dynamically linked. TLS to CKAN uses the bundled Mozilla root certificates, so a CKAN
behind a private CA needs the root added to the build.

## Develop

```sh
cargo test                                     # unit tests and the API tests against a mock CKAN (tests/api.rs)
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

Built and tested with Rust 1.99 (the image and locally).

| | |
|---|---|
| `src/api.rs` | the routes |
| `src/ckan.rs` | the calls to CKAN |
| `src/search.rs` | the Solr query: escaping, fuzzy terms, sort, facet query, temporal coverage |
| `src/filters.rs` | the filter settings and the mapping of CKAN facets to filters |
| `src/dataset.rs`, `src/lenient.rs` | CKAN dataset to API dataset; tolerant readers for the shapes CKAN sends |
| `src/help.rs` | help texts per property |
| `src/model.rs` | **generated** from `openapi/discovery.yaml` |

The model is generated, not edited. After a change of the contract:

```sh
python3 -m venv .venv && .venv/bin/pip install pyyaml
.venv/bin/python tools/gen_model.py > src/model.rs
```

Every CKAN field is read tolerantly: one value or a list, a text or an object, `{}` or `""` for nothing. A value in a
shape that is not known reads as absent, so that one odd value does not make a whole dataset unreadable.

### Comparing with the Java service

`tools/parity.py` sends the same requests to this service and to a running Java discovery service and reports every
JSON path that differs, with examples. It is how the port was verified, and what to run after a change of the mapping:

```sh
python3 tools/parity.py --java http://localhost:8090 --rust http://localhost:8080 --ckan http://localhost:5000 retrieve
python3 tools/parity.py ... search      # the requests of tools/search_cases.py
python3 tools/parity.py ... filters
```

Expect differences exactly for the removed and added properties, and for what the Java service cannot read (it crashes
on the v2.1 fields `alternate_identifier`, `provenance` and `was_generated_by[].dct_type`, so put a proxy between it
and CKAN that drops them). The search differs from the Java service on purpose in three places: the free text is read by
Solr's `edismax` parser (the Java service sends `cancer~1` to CKAN's default `dismax`, where the suffix is a stray token
`1` and nonsense matches most of the catalogue), results are ranked by relevance, and a dataset without an identifier is
found like any other (the Java service hides it). The filters of a search that finds nothing are also kept (the Java
service returns none). `tools/parity.py search` matches the datasets by identifier, not by position, and counts these
differences apart as "expected"; only another difference is reported and sets the exit status.

### Phrase boost

A search for two or more words (up to ten) also asks for them as a phrase, next to each other and in that order, in the
fields whose values are phrases: title 20, health condition of interest 20, keywords 16, domain of the data 16,
anatomical location 14, measurement technique 14, description 10, publisher 4 (`SEARCH_PHRASE_FIELDS`). A dataset that has "blood
pressure" in its title then ranks above one that has the two words in different places. It changes the order only:
the same datasets are found.

It is part of the query text (`((blood OR blood~1) (pressure OR pressure~2)) OR title:"blood pressure"^20 OR ...`)
and not Solr's `pf`, because CKAN does not pass `pf` or `bq` on and Solr would build the phrase from the fuzzy forms.
The whole is one group, because CKAN's `mm` is applied to the top-level clauses.

### Help texts from a file

By default the texts of the information icons come from the CKAN schema (text only). Set `HELPTEXT_FILTERS_SOURCE` and/or
`HELPTEXT_DATASET_SOURCE` to a YAML file, a local path or an http(s) URL, and that endpoint takes them from the file
instead, with links and per language, so that they can be edited without a release. The format and the files are those
of the `catalogue-information-boxes` repository: per filter key (`access_rights`) or per property of the dataset in the
API (`description`, `publishers`), a `text` per language and an optional `link` with `label` (per language, a text or
a list) and `value` (a list of URLs). The language of the request picks the text (`nl-NL` is `nl`), else English; if
labels and URLs are not the same number the shorter list is filled up with `More info` and `#`.

A file is read again when it is older than `HELPTEXT_CACHE_TTL_SECONDS`. If reading fails the last good copy stays; with
no copy the filters or properties have no help text (CKAN is not asked in that case). One entry that cannot be read is
logged and left out, not the whole file.

### Checking the free-text search

`tools/search_behaviour.py` asks a running service questions only the real Solr can answer: a typo finds the same
datasets as the word, nonsense finds nothing, and input that looks like Solr syntax (`AND`, `"`, `~2`, `{!dismax}`)
is answered, not refused. Run it after a change of how the query is built, against any CKAN with a few datasets:

```sh
python3 tools/search_behaviour.py --dds http://localhost:8080
```

## CI and releases

Like the other Health-RI repositories:

- **CI** (`ci.yml`, on every pull request and on `main`): rustfmt, clippy and the tests; a check that `src/model.rs`
  is what the generator makes of the contract; a build of the image with a smoke test of `/health`. The job
  `test-summary` is the one check the branch ruleset should require.
- **Commit messages** follow [Conventional Commits](https://www.conventionalcommits.org) and are checked on pull
  requests (`commitlint.yml`).
- **CodeQL** and a weekly **Trivy** scan of the image; **Dependabot** for Cargo, the Dockerfile and the workflows.
- **Releases** are made by hand, see [Releasing](#releasing).
- **SonarCloud** scans the source when the `SONAR_TOKEN` secret is set; without it the job is skipped.

## Releasing

Actions > Release > Run workflow, on the default branch. Choose `bump` (`patch`, `minor` or `major`) and leave
`dry_run` off to publish.

- The version is the latest `vX.Y.Z` tag raised by `bump`. The first release is `1.0.0`, whatever `bump` says.
- The run refuses a commit whose `test-summary` check has not succeeded.
- It writes the version into `Cargo.toml` and `Cargo.lock` on a release commit, builds and scans the image from that
  commit (a CRITICAL finding fails the run), then pushes:
  - `ghcr.io/health-ri/healthri-discovery-service:X.Y.Z`, `:X.Y` and `:<full commit SHA>`, with an SBOM and provenance;
  - the tag `vX.Y.Z` and a GitHub release with generated notes.
- The release commit is reachable from the tag only; `main` keeps the `0.0.0` placeholder. Nothing is deployed: change
  the image tag in healthri-infra-as-code.
- **Dry run** (`dry_run` on): builds and scans the image and shows the version in the run summary; it publishes
  nothing, not even the tag.

## Licence

[Apache License 2.0](LICENSE). Parts are ported from the GDI User Portal dataset discovery service
(Copyright PNED G.I.E., Apache 2.0); see [NOTICE](NOTICE).

// SPDX-License-Identifier: Apache-2.0
//! The API as a client sees it, against a CKAN that is a mock server: what is asked of CKAN and what is answered.
#![recursion_limit = "256"]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use healthri_discovery_service::app;
use healthri_discovery_service::config::Config;
use healthri_discovery_service::filters::DatasetSettings;

const ACTION: &str = "/api/3/action/";

/// Markdown with what a renderer is picky about: a hard break, a list, a table, a code fence, a link, an indented
/// code block, HTML characters, a CRLF line and non-ASCII text.
const MARKDOWN: &str = "# Cohort\r\n\r\nA **long-running** cohort.  \nSecond line, see [the protocol](https://example.org/p?a=1&b=2).\n\n- one\n- two\n  - nested\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```sql\nselect * from t where a < 3 and b > 'é';\n```\n\n    indented code\n\n<b>raw html</b> & more — ✓ 🧬";

struct Rig {
    ckan: MockServer,
    app: Router,
}

async fn rig() -> Rig {
    rig_with_query_fields(healthri_discovery_service::search::query_fields(None)).await
}

async fn rig_with_query_fields(query_fields: Option<String>) -> Rig {
    rig_with(query_fields, healthri_discovery_service::search::phrase_fields(None)).await
}

/// A rig that does not boost phrases: the text reaches CKAN as the words only.
async fn rig_without_phrases() -> Rig {
    rig_with(healthri_discovery_service::search::query_fields(None), None).await
}

async fn rig_with(query_fields: Option<String>, phrase_fields: Option<String>) -> Rig {
    rig_with_help(query_fields, phrase_fields, Default::default()).await
}

async fn rig_with_help(
    query_fields: Option<String>,
    phrase_fields: Option<String>,
    help_texts: healthri_discovery_service::help_source::HelpTextSources,
) -> Rig {
    let ckan = MockServer::start().await;
    let config = Config {
        ckan_url: ckan.uri(),
        port: 0,
        default_language: Some("en-GB".to_string()),
        cors_origins: vec!["http://localhost:3000".to_string()],
        ckan_timeout: std::time::Duration::from_secs(5),
        query_fields,
        phrase_fields,
        help_texts,
        datasets: DatasetSettings::from_env(),
    };
    Rig { app: app(config).expect("the app builds"), ckan }
}

fn action_result(result: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"success": true, "result": result}))
}

async fn show(ckan: &MockServer, id: &str, package: Value) {
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}enhanced_package_show")))
        .and(query_param("id", id))
        .respond_with(action_result(package))
        .mount(ckan)
        .await;
}

async fn not_found(ckan: &MockServer, id: &str) {
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}enhanced_package_show")))
        .and(query_param("id", id))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"success": false, "error": {"__type": "Not Found Error"}})),
        )
        .mount(ckan)
        .await;
}

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }
    fn text(&self) -> String {
        String::from_utf8(self.body.clone()).unwrap()
    }
}

async fn send(app: &Router, request: Request<Body>) -> Answer {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    Answer { status, headers, body }
}

async fn get(app: &Router, uri: &str) -> Answer {
    send(app, Request::get(uri).body(Body::empty()).unwrap()).await
}

async fn get_in(app: &Router, uri: &str, language: &str) -> Answer {
    send(app, Request::get(uri).header("accept-language", language).body(Body::empty()).unwrap()).await
}

async fn search(app: &Router, body: &str) -> Answer {
    send(
        app,
        Request::post("/api/v1/datasets/search")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

/// A dataset as CKAN serves it with the Health-RI v2.1 profile.
fn package() -> Value {
    json!({
        "id": "d1",
        "identifier": "https://example.org/d1",
        "title": "Cohort one",
        "notes": MARKDOWN,
        "type": "dataset",
        "owner_org": "org-1",
        "issued": "2024-05-01T10:00:00+00:00",
        "modified": "2025-01-02",
        "publisher": [{"name": "Publisher", "uri": "https://example.org/pub", "email": "p@example.org", "url": ["https://example.org"]}],
        "contact": [{"name": "Contact", "email": "c@example.org", "uri": "https://example.org/contact", "url": ["https://example.org/c"]}],
        "theme": [{"name": "http://publications.europa.eu/resource/authority/data-theme/HEAL", "display_name": "Health", "count": null}],
        "access_rights": {"name": "http://publications.europa.eu/resource/authority/access-right/RESTRICTED", "display_name": "Restricted", "count": null},
        "has_topic": [{"name": "http://edamontology.org/topic_0622", "display_name": "Genomics", "count": null}],
        "measurement_technique": [{"name": "http://edamontology.org/topic_3673", "display_name": "Whole genome sequencing", "count": null}],
        "anatomical_location_covered": [{"name": "http://snomed.info/id/39607008", "display_name": "Lung", "count": null}],
        "health_condition_of_interest": [{"name": "http://snomed.info/id/22298006", "display_name": "Infarction", "count": null}],
        "alternate_identifier": [{"notation": "id-1", "schema_agency": "Agency"}],
        "provenance": [{"label_translated": {"nl": "Handmatig", "en": "By hand"}}],
        "version_notes": MARKDOWN,
        "population_coverage": MARKDOWN,
        "was_generated_by": [{"uri": "https://example.org/activity", "dct_type": [{"name": "http://x/type", "display_name": "Type", "count": null}]}],
        "qualified_relation": [{"uri": "https://example.org/rel", "relation": ["https://example.org/other"], "role": [{"name": "http://iana/role", "display_name": "Role", "count": null}]}],
        "temporal_coverage": [{"start": "2000-01-01", "end": "2010-12-31"}],
        "tags": [{"name": "epidemiology"}, {"name": "cohort"}],
        "variables": [{"title": "Variables", "tables": [{"title": "Table", "columns": [{"name": "age", "title": "Age", "description": MARKDOWN, "datatype": "integer"}]}]}],
        "resources": [{
            "id": "r1",
            "name": "Data file",
            "description": MARKDOWN,
            "access_url": "https://example.org/data",
            "access_services": [{"title": "Service", "description": MARKDOWN, "endpoint_description": MARKDOWN, "uri": "https://example.org/svc",
                                  "alternate_identifier": [{"notation": "svc-1", "schema_agency": "Agency"}], "endpoint_url": ["https://example.org/endpoint"]}]
        }]
    })
}

// ---- retrieving a dataset ----

#[tokio::test]
async fn a_dataset_is_mapped_with_the_health_ri_properties() {
    let rig = rig().await;
    show(&rig.ckan, "d1", package()).await;

    let answer = get(&rig.app, "/api/v1/datasets/d1").await;

    assert_eq!(answer.status, StatusCode::OK);
    let body = answer.json();
    assert_eq!(body["id"], "d1");
    assert_eq!(body["title"], "Cohort one");
    assert_eq!(body["ownerOrg"], "org-1");
    assert_eq!(body["themes"][0]["label"], "Health");
    assert_eq!(body["accessRights"]["label"], "Restricted");
    assert_eq!(body["publishers"][0]["name"], "Publisher");
    assert_eq!(body["contacts"][0]["uri"], "https://example.org/contact");
    assert_eq!(body["hasTopic"][0]["label"], "Genomics");
    assert_eq!(body["measurementTechnique"][0]["value"], "http://edamontology.org/topic_3673");
    assert_eq!(body["anatomicalLocationCovered"][0]["label"], "Lung");
    assert_eq!(body["healthConditionOfInterest"][0]["label"], "Infarction");
    assert_eq!(body["alternateIdentifier"], json!([{"notation": "id-1", "schemaAgency": "Agency"}]));
    assert_eq!(body["provenance"], json!([{"label": "By hand"}]));
    assert_eq!(body["provenanceActivity"][0]["dctType"][0]["label"], "Type");
    assert_eq!(body["qualifiedRelation"][0]["uri"], "https://example.org/rel");
    assert_eq!(body["keywords"], json!(["epidemiology", "cohort"]));
    assert_eq!(body["distributions"][0]["accessService"][0]["uri"], "https://example.org/svc");
    assert_eq!(body["distributions"][0]["accessService"][0]["alternateIdentifier"][0]["notation"], "svc-1");
}

#[tokio::test]
async fn properties_outside_the_v2_1_model_are_not_in_the_answer() {
    let rig = rig().await;
    show(&rig.ckan, "d1", package()).await;

    let body = get(&rig.app, "/api/v1/datasets/d1").await.json();

    for gone in [
        "hdab",
        "hdabCoordinator",
        "custodian",
        "trustedDataHolder",
        "healthCategory",
        "publisherCoverage",
        "hasStructuredData",
        "relatedResource",
        "spatialResolutionInMeters",
        "spatial",
        "homepage",
        "datasetRelationships",
        "dataDictionary",
        "catalogue",
    ] {
        assert!(body.get(gone).is_none(), "{gone} is still in the answer");
    }
    assert!(body["publishers"][0].get("telephone").is_none());
    assert!(body["publishers"][0].get("openingHours").is_none());
    assert!(body["distributions"][0].get("hasPolicy").is_none());
}

#[tokio::test]
async fn markdown_in_every_description_is_handed_on_as_written() {
    let rig = rig().await;
    show(&rig.ckan, "d1", package()).await;

    let body = get(&rig.app, "/api/v1/datasets/d1").await.json();

    assert_eq!(body["description"], MARKDOWN, "dataset description");
    assert_eq!(body["versionNotes"], MARKDOWN, "version notes");
    assert_eq!(body["populationCoverage"], MARKDOWN, "population coverage");
    assert_eq!(body["distributions"][0]["description"], MARKDOWN, "distribution description");
    let service = &body["distributions"][0]["accessService"][0];
    assert_eq!(service["description"], MARKDOWN, "access service description");
    assert_eq!(service["endpointDescription"], MARKDOWN, "endpoint description");
    assert_eq!(body["variables"][0]["tables"][0]["columns"][0]["description"], MARKDOWN, "column description");
}

#[tokio::test]
async fn a_description_keeps_its_leading_white_space() {
    let rig = rig().await;
    let indented = "    code first\n\ntext after\n\n";
    let mut dataset = package();
    dataset["notes"] = json!(indented);
    dataset["variables"][0]["tables"][0]["columns"][0]["description"] = json!(indented);
    show(&rig.ckan, "d1", dataset).await;

    let body = get(&rig.app, "/api/v1/datasets/d1").await.json();

    assert_eq!(body["description"], indented);
    assert_eq!(body["variables"][0]["tables"][0]["columns"][0]["description"], indented);
}

#[tokio::test]
async fn the_description_is_json_encoded_as_utf8() {
    let rig = rig().await;
    show(&rig.ckan, "d1", package()).await;

    let answer = get(&rig.app, "/api/v1/datasets/d1").await;

    assert!(answer.headers["content-type"].to_str().unwrap().starts_with("application/json"));
    assert!(answer.text().contains("🧬"), "non-ASCII text must not be lost or escaped to something else");
}

#[tokio::test]
async fn the_language_of_the_request_goes_to_ckan() {
    let rig = rig().await;
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}enhanced_package_show")))
        .and(header("accept-language", "nl-nl"))
        .respond_with(action_result(json!({"id": "d1", "title": "Titel"})))
        .expect(1)
        .mount(&rig.ckan)
        .await;

    let answer = get_in(&rig.app, "/api/v1/datasets/d1", "en;q=0.5, nl-NL;q=0.9").await;

    assert_eq!(answer.json()["title"], "Titel");
}

#[tokio::test]
async fn without_a_language_the_default_one_is_asked() {
    let rig = rig().await;
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}enhanced_package_show")))
        .and(header("accept-language", "en-GB"))
        .respond_with(action_result(json!({"id": "d1", "title": "Title"})))
        .expect(1)
        .mount(&rig.ckan)
        .await;

    assert_eq!(get(&rig.app, "/api/v1/datasets/d1").await.status, StatusCode::OK);
}

#[tokio::test]
async fn help_texts_come_from_ckan_with_their_white_space_normalised() {
    let rig = rig().await;
    show(&rig.ckan, "d1", package()).await;
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}gdi_dataset_help_texts_show")))
        .respond_with(action_result(json!({"notes_translated": "A free\n  text.", "has_topic": "The topic."})))
        .mount(&rig.ckan)
        .await;

    let body = get(&rig.app, "/api/v1/datasets/d1").await.json();

    assert_eq!(body["helpText"]["description"]["text"], "A free text.");
    assert_eq!(body["helpText"]["description"]["link"], json!({"label": [], "value": []}));
    assert_eq!(body["helpText"]["hasTopic"]["text"], "The topic.");
}

/// A YAML file of help texts in the temporary directory, for a test of its own.
fn help_file(name: &str, content: &str) -> String {
    let path = std::env::temp_dir().join(format!("{}-{name}.yaml", std::process::id()));
    std::fs::write(&path, content).unwrap();
    path.to_str().unwrap().to_string()
}

async fn rig_with_help_files(filters: Option<String>, dataset: Option<String>) -> Rig {
    rig_with_help(
        healthri_discovery_service::search::query_fields(None),
        healthri_discovery_service::search::phrase_fields(None),
        healthri_discovery_service::help_source::HelpTextSources {
            filters,
            dataset,
            cache_ttl: std::time::Duration::from_secs(60),
        },
    )
    .await
}

async fn no_call_to(ckan: &MockServer, action: &str) {
    let requests = ckan.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| !r.url.path().ends_with(action)), "{action} was called");
}

#[tokio::test]
async fn the_help_texts_of_a_dataset_can_come_from_a_yaml_file_with_links_in_the_language_asked() {
    let file = help_file(
        "dataset",
        "description:\n  text: {en: \"The description.\", nl: \"De beschrijving.\"}\n  link:\n    label: {en: [\"More info\"], nl: [\"Meer info\"]}\n    value: [\"https://example.org/d\"]\nhasTopic:\n  text: {en: \"The topic.\"}\n",
    );
    let rig = rig_with_help_files(None, Some(file)).await;
    show(&rig.ckan, "d1", package()).await;

    let request =
        Request::get("/api/v1/datasets/d1").header("accept-language", "nl-NL,nl;q=0.9").body(Body::empty()).unwrap();
    let body = send(&rig.app, request).await.json();

    assert_eq!(
        body["helpText"]["description"],
        json!({"text": "De beschrijving.", "link": {"label": ["Meer info"], "value": ["https://example.org/d"]}})
    );
    assert_eq!(body["helpText"]["hasTopic"], json!({"text": "The topic.", "link": {"label": [], "value": []}}));
    assert!(body["helpText"].get("title").is_none(), "no text in the file, none shown");
    no_call_to(&rig.ckan, "gdi_dataset_help_texts_show").await;
}

#[tokio::test]
async fn the_help_texts_of_the_filters_can_come_from_a_yaml_file() {
    let file = help_file("filters", "theme:\n  text: {en: \"Pick a theme.\"}\n");
    let rig = rig_with_help_files(Some(file), None).await;
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .respond_with(action_result(json!({"count": 3, "results": [], "search_facets": {
            "theme": {"title": "Theme", "items": [{"name": "HEAL", "display_name": "Health", "count": 3}]},
            "tags": {"title": "Tags", "items": []}}})))
        .mount(&rig.ckan)
        .await;

    let body = get(&rig.app, "/api/v1/filters").await.json();

    let filters = body.as_array().unwrap();
    let find = |key: &str| filters.iter().find(|f| f["key"] == key).unwrap();
    assert_eq!(find("theme")["helpText"], json!({"text": "Pick a theme.", "link": {"label": [], "value": []}}));
    assert!(find("tags").get("helpText").is_none());
    no_call_to(&rig.ckan, "gdi_filter_help_texts_show").await;
}

#[tokio::test]
async fn a_help_text_file_that_cannot_be_read_leaves_the_filters_without_help_texts() {
    let rig = rig_with_help_files(Some("/no/such/help.yaml".into()), None).await;
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .respond_with(action_result(json!({"count": 0, "results": [], "search_facets": {
            "theme": {"title": "Theme", "items": []}}})))
        .mount(&rig.ckan)
        .await;

    let answer = get(&rig.app, "/api/v1/filters").await;

    assert_eq!(answer.status, StatusCode::OK);
    assert!(answer.json().as_array().unwrap().iter().all(|f| f.get("helpText").is_none()));
}

#[tokio::test]
async fn a_dataset_still_comes_when_the_help_texts_fail() {
    let rig = rig().await;
    show(&rig.ckan, "d1", package()).await;
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}gdi_dataset_help_texts_show")))
        .respond_with(ResponseTemplate::new(500))
        .mount(&rig.ckan)
        .await;

    let answer = get(&rig.app, "/api/v1/datasets/d1").await;

    assert_eq!(answer.status, StatusCode::OK);
    assert!(answer.json().get("helpText").is_none());
}

#[tokio::test]
async fn series_of_a_dataset_are_resolved_and_a_missing_one_stands_for_itself() {
    let rig = rig().await;
    let mut dataset = package();
    dataset["in_series"] = json!(["s1", "s2"]);
    show(&rig.ckan, "d1", dataset).await;
    show(
        &rig.ckan,
        "s1",
        json!({"id": "s1", "identifier": "series-1", "title": "Series", "notes": MARKDOWN, "type": "dataset_series",
               "frequency": {"name": "http://f/ANNUAL", "display_name": "Annual", "count": null}}),
    )
    .await;
    not_found(&rig.ckan, "s2").await;

    let body = get(&rig.app, "/api/v1/datasets/d1").await.json();

    assert_eq!(body["inSeries"][0]["title"], "Series");
    assert_eq!(body["inSeries"][0]["description"], MARKDOWN, "series description");
    assert_eq!(body["inSeries"][0]["frequency"]["label"], "Annual");
    assert_eq!(
        body["inSeries"][1],
        json!({"id": "s2", "identifier": "s2", "title": "s2", "applicableLegislation": [], "contacts": [], "spatial": [], "publishers": [], "temporalCoverage": []})
    );
}

#[tokio::test]
async fn an_unknown_dataset_is_a_404_with_the_error_body_of_the_api() {
    let rig = rig().await;
    not_found(&rig.ckan, "zzz").await;

    let answer = get(&rig.app, "/api/v1/datasets/zzz").await;

    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.json(), json!({"title": "Dataset Not Found", "status": 404, "detail": "Dataset zzz not found"}));
}

#[tokio::test]
async fn a_failing_ckan_is_a_500_with_the_error_body_of_the_api() {
    let rig = rig().await;
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}enhanced_package_show")))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({"success": false, "error": {"message": "boom"}})))
        .mount(&rig.ckan)
        .await;

    let answer = get(&rig.app, "/api/v1/datasets/d1").await;

    assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
    let body = answer.json();
    assert_eq!(body["title"], "Not expected exception");
    assert_eq!(body["status"], 500);
    assert_eq!(body["detail"], "boom");
}

// ---- exports ----

#[tokio::test]
async fn a_dataset_is_exported_as_ckan_serializes_it_with_the_token_of_the_caller() {
    let rig = rig().await;
    Mock::given(method("GET"))
        .and(path("/dataset/d1.ttl"))
        .and(header("authorization", "Bearer secret"))
        .respond_with(ResponseTemplate::new(200).set_body_string("@prefix dcat: <http://www.w3.org/ns/dcat#> ."))
        .expect(1)
        .mount(&rig.ckan)
        .await;

    let answer = send(
        &rig.app,
        Request::get("/api/v1/datasets/d1.ttl").header("authorization", "Bearer secret").body(Body::empty()).unwrap(),
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.headers["content-type"], "text/turtle");
    assert_eq!(answer.headers["content-disposition"], "attachment; filename=\"d1.ttl\"");
    assert_eq!(answer.text(), "@prefix dcat: <http://www.w3.org/ns/dcat#> .");
}

#[tokio::test]
async fn the_export_formats_have_their_media_types() {
    let rig = rig().await;
    for (format, media_type) in
        [("jsonld", "application/ld+json"), ("rdf", "application/rdf+xml"), ("ttl", "text/turtle")]
    {
        Mock::given(method("GET"))
            .and(path(format!("/dataset/d1.{format}")))
            .respond_with(ResponseTemplate::new(200).set_body_string("x"))
            .mount(&rig.ckan)
            .await;
        let answer = get(&rig.app, &format!("/api/v1/datasets/d1.{format}")).await;
        assert_eq!(answer.headers["content-type"], media_type, "{format}");
    }
}

#[tokio::test]
async fn an_unknown_export_format_is_a_400_and_an_unknown_dataset_a_404() {
    let rig = rig().await;
    Mock::given(method("GET"))
        .and(path("/dataset/zzz.ttl"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&rig.ckan)
        .await;

    let format = get(&rig.app, "/api/v1/datasets/d1.xyz").await;
    assert_eq!(format.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        format.json(),
        json!({"title": "Not expected argument", "status": 400, "detail": "Unsupported format: xyz"})
    );

    let unknown = get(&rig.app, "/api/v1/datasets/zzz.ttl").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
}

// ---- searching ----

fn search_result() -> Value {
    json!({
        "count": 42,
        "results": [package()],
        "search_facets": {
            "theme": {"title": "Theme", "items": [{"name": "HEAL", "display_name": "Health", "count": 40}]},
            "modified": {"title": "Modified", "items": [{"name": "2024-05-01T10:00:00+00:00", "display_name": "x", "count": 1}, {"name": "2025-01-02T00:00:00+00:00", "display_name": "y", "count": 2}]}
        }
    })
}

async fn search_mock(ckan: &MockServer, request: Value) {
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .and(body_partial_json(request))
        .respond_with(action_result(search_result()))
        .expect(1)
        .mount(ckan)
        .await;
}

#[tokio::test]
async fn a_search_asks_ckan_for_the_text_the_facets_the_sort_and_the_page() {
    let rig = rig_without_phrases().await;
    search_mock(
        &rig.ckan,
        json!({
            "q": "(cancer OR cancer~1) a\\:b",
            "defType": "edismax",
            "fq": "theme:(\"HEAL\" OR \"EDUC\") AND number_of_records:[5 TO *]",
            "sort": "title_string asc, score desc",
            "rows": 5,
            "start": 10,
            "facet.limit": -1,
        }),
    )
    .await;

    let answer = search(
        &rig.app,
        r#"{"query": "cancer a:b", "rows": 5, "start": 10, "sort": "title_string asc", "facets": [
            {"source": "ckan", "type": "DROPDOWN", "key": "theme", "value": "HEAL", "operator": "="},
            {"source": "ckan", "type": "DROPDOWN", "key": "theme", "value": "EDUC", "operator": "="},
            {"source": "ckan", "type": "NUMBER", "key": "number_of_records", "value": "5", "operator": ">="},
            {"source": "beacon", "type": "DROPDOWN", "key": "ignored", "value": "x", "operator": "="}]}"#,
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
}

/// The members of the one search request that reached CKAN.
async fn the_search_ckan_received(ckan: &MockServer) -> Value {
    let requests = ckan.received_requests().await.unwrap();
    let searches: Vec<_> = requests.iter().filter(|r| r.url.path().ends_with("enhanced_package_search")).collect();
    assert_eq!(searches.len(), 1);
    serde_json::from_slice(&searches[0].body).unwrap()
}

#[tokio::test]
async fn the_free_text_is_read_by_the_edismax_parser_so_the_fuzzy_operator_is_one() {
    // With CKAN's default parser, dismax, `~1` is a stray token `1` that most datasets contain.
    let rig = rig().await;
    search_mock(&rig.ckan, json!({"q": "(epidemiolgy OR epidemiolgy~2)", "defType": "edismax"})).await;

    let answer = search(&rig.app, r#"{"query": "epidemiolgy"}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn the_free_text_is_searched_in_the_weighted_fields_of_the_model_by_default() {
    let rig = rig().await;
    search_mock(&rig.ckan, json!({"q": "(cancer OR cancer~1)", "defType": "edismax"})).await;

    let answer = search(&rig.app, r#"{"query": "cancer"}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
    let sent = the_search_ckan_received(&rig.ckan).await;
    let qf = sent["qf"].as_str().expect("a qf is sent");
    assert!(qf.starts_with("title^10 search_title_translated^10 search_health_condition_of_interest^10 "), "{qf}");
    assert!(qf.contains(" notes^5 "), "{qf}");
    assert!(qf.contains(" search_publisher^2 "), "{qf}");
    assert!(qf.split_whitespace().all(|field| field != "text"), "the catch-all field is not searched: {qf}");
    assert!(qf.contains(" search_creator ") && qf.ends_with(" search_provenance"), "{qf}");
}

#[tokio::test]
async fn the_fields_and_weights_of_the_free_text_can_be_set() {
    let rig = rig_with_query_fields(healthri_discovery_service::search::query_fields(Some("title^3 text"))).await;
    search_mock(&rig.ckan, json!({"q": "(cancer OR cancer~1)", "defType": "edismax", "qf": "title^3 text"})).await;

    let answer = search(&rig.app, r#"{"query": "cancer"}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn ckan_can_be_left_to_choose_the_fields() {
    let rig = rig_with_query_fields(healthri_discovery_service::search::query_fields(Some("ckan"))).await;
    search_mock(&rig.ckan, json!({"q": "(cancer OR cancer~1)", "defType": "edismax"})).await;

    let answer = search(&rig.app, r#"{"query": "cancer"}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert!(the_search_ckan_received(&rig.ckan).await.get("qf").is_none());
}

#[tokio::test]
async fn a_search_without_text_sends_no_fields_either() {
    let rig = rig().await;
    search_mock(&rig.ckan, json!({"rows": 10})).await;

    let answer = search(&rig.app, r#"{"query": ""}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert!(the_search_ckan_received(&rig.ckan).await.get("qf").is_none());
}

#[tokio::test]
async fn a_search_without_text_does_not_name_a_parser() {
    for body in [r#"{}"#, r#"{"query": ""}"#, r#"{"query": "   "}"#, r#"{"query": null}"#] {
        let rig = rig().await;
        search_mock(&rig.ckan, json!({"rows": 10})).await;

        let answer = search(&rig.app, body).await;

        assert_eq!(answer.status, StatusCode::OK, "{body}");
        let sent = the_search_ckan_received(&rig.ckan).await;
        assert!(sent.get("defType").is_none(), "{body}: {sent}");
    }
}

#[tokio::test]
async fn text_that_looks_like_solr_syntax_reaches_ckan_escaped_under_edismax() {
    // edismax reads operators, so what the user types must arrive with its syntax characters escaped. The double
    // quote stays: it is how a user asks for a phrase.
    let rig = rig_without_phrases().await;
    search_mock(&rig.ckan, json!({"q": "\\(a\\) \\-b \"c\" x\\:y", "defType": "edismax"})).await;

    let answer = search(&rig.app, r#"{"query": "(a) -b \"c\" x:y"}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn two_words_or_more_are_also_asked_as_a_phrase_in_the_fields_that_hold_phrases() {
    let rig = rig().await;
    let phrases = healthri_discovery_service::search::phrase_fields(None).unwrap();
    let clauses: Vec<String> = phrases
        .split(' ')
        .map(|entry| {
            let (field, weight) = entry.split_once('^').unwrap();
            format!("{field}:\"blood pressure\"^{weight}")
        })
        .collect();
    let expected = format!("(((blood OR blood~1) (pressure OR pressure~2)) OR {})", clauses.join(" OR "));
    search_mock(&rig.ckan, json!({"q": expected, "defType": "edismax"})).await;

    let answer = search(&rig.app, r#"{"query": "blood pressure"}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert!(expected.contains("title:\"blood pressure\"^20"));
}

#[tokio::test]
async fn one_word_and_a_very_long_text_are_not_asked_as_a_phrase() {
    let rig = rig().await;
    let long = "one two three four five six seven eight nine ten eleven";
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .respond_with(action_result(search_result()))
        .expect(2)
        .mount(&rig.ckan)
        .await;

    search(&rig.app, r#"{"query": "cancer"}"#).await;
    search(&rig.app, &json!({"query": long}).to_string()).await;

    let requests = rig.ckan.received_requests().await.unwrap();
    for request in requests.iter().filter(|r| r.url.path().ends_with("enhanced_package_search")) {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert!(!body["q"].as_str().unwrap().contains("title:"), "{body}");
    }
}

#[tokio::test]
async fn the_phrase_boost_can_be_set_or_turned_off() {
    let rig = rig_with(
        healthri_discovery_service::search::query_fields(None),
        healthri_discovery_service::search::phrase_fields(Some("title^3")),
    )
    .await;
    search_mock(&rig.ckan, json!({"q": "(((heart OR heart~1) (disease OR disease~1)) OR title:\"heart disease\"^3)"}))
        .await;
    assert_eq!(search(&rig.app, r#"{"query": "heart disease"}"#).await.status, StatusCode::OK);

    let off = rig_with(
        healthri_discovery_service::search::query_fields(None),
        healthri_discovery_service::search::phrase_fields(Some("none")),
    )
    .await;
    search_mock(&off.ckan, json!({"q": "(heart OR heart~1) (disease OR disease~1)"})).await;
    assert_eq!(search(&off.app, r#"{"query": "heart disease"}"#).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_search_without_a_body_uses_the_defaults() {
    let rig = rig().await;
    search_mock(
        &rig.ckan,
        json!({"fq": "", "sort": "score desc, metadata_modified desc", "rows": 10, "start": 0, "facet.limit": -1}),
    )
    .await;

    let answer = send(&rig.app, Request::post("/api/v1/datasets/search").body(Body::empty()).unwrap()).await;

    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn nulls_in_a_search_are_as_good_as_absent_members() {
    let rig = rig().await;
    search_mock(&rig.ckan, json!({"rows": 10})).await;

    let answer =
        search(&rig.app, r#"{"query": null, "facets": null, "rows": null, "sort": null, "operator": null}"#).await;

    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn a_search_answer_has_the_count_the_datasets_and_the_filters() {
    let rig = rig().await;
    search_mock(&rig.ckan, json!({"rows": 10})).await;
    Mock::given(method("GET"))
        .and(path(format!("{ACTION}gdi_filter_help_texts_show")))
        .respond_with(action_result(json!({"theme": "The   theme\nof it."})))
        .mount(&rig.ckan)
        .await;

    let body = search(&rig.app, "{}").await.json();

    assert_eq!(body["count"], 42);
    assert_eq!(body["results"][0]["id"], "d1");
    assert_eq!(body["results"][0]["description"], MARKDOWN, "description in a search result");
    assert!(body.get("beaconError").is_none());
    let theme = body["facets"].as_array().unwrap().iter().find(|f| f["key"] == "theme").unwrap();
    assert_eq!(theme["source"], "ckan");
    assert_eq!(theme["type"], "DROPDOWN");
    assert_eq!(theme["label"], "Theme");
    assert_eq!(theme["values"], json!([{"value": "HEAL", "label": "Health", "count": 40}]));
    assert_eq!(theme["helpText"]["text"], "The theme of it.");
    let modified = body["facets"].as_array().unwrap().iter().find(|f| f["key"] == "modified").unwrap();
    assert_eq!(modified["type"], "DATETIME");
    assert_eq!(modified["range"], json!({"min": "2024-05-01T10:00Z", "max": "2025-01-02T00:00Z"}));
    assert_eq!(modified["operators"], json!(["=", ">", "<", ">=", "<="]));
}

#[tokio::test]
async fn the_temporal_coverage_goes_to_ckan_as_its_two_bounds() {
    let rig = rig().await;
    search_mock(
        &rig.ckan,
        json!({"ext_temporal_min": "2020-01-01T00:00:00Z", "ext_temporal_max": "2021-01-01T00:00:00Z", "fq": ""}),
    )
    .await;

    let answer = search(
        &rig.app,
        r#"{"facets": [
            {"source": "ckan", "type": "DATETIME", "key": "temporal_coverage", "value": "2020-01-01", "operator": ">="},
            {"source": "ckan", "type": "DATETIME", "key": "temporal_coverage", "value": "2020-12-31", "operator": "<="}]}"#,
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn a_temporal_coverage_that_ends_before_it_starts_is_refused_before_ckan_is_asked() {
    let rig = rig().await;

    let answer = search(
        &rig.app,
        r#"{"facets": [
            {"source": "ckan", "type": "DATETIME", "key": "temporal_coverage", "value": "2022-01-01", "operator": ">="},
            {"source": "ckan", "type": "DATETIME", "key": "temporal_coverage", "value": "2020-01-01", "operator": "<="}]}"#,
    )
    .await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.json()["title"], "Invalid Facet");
    assert_eq!(answer.json()["detail"], "temporal_coverage: min date must be equal to or smaller than max date");
    assert!(rig.ckan.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_search_that_is_not_json_is_a_400() {
    let rig = rig().await;

    let answer = search(&rig.app, "{not json").await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.json()["status"], 400);
}

#[tokio::test]
async fn a_search_larger_than_a_mebibyte_is_refused_before_it_is_parsed() {
    let rig = rig().await;
    let huge = format!(r#"{{"query": "{}"}}"#, "a".repeat(1024 * 1024 + 1));

    let answer = search(&rig.app, &huge).await;

    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn a_search_of_a_mebibyte_or_less_is_parsed() {
    let rig = rig().await;
    search_mock(&rig.ckan, json!({})).await;
    let padded = format!(r#"{{"query": "x", "pad": "{}"}}"#, " ".repeat(1000));

    let answer = search(&rig.app, &padded).await;

    assert_eq!(answer.status, StatusCode::OK);
}

// ---- filters ----

#[tokio::test]
async fn the_filters_are_the_facets_of_ckan_in_their_groups() {
    let rig = rig().await;
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .and(body_partial_json(json!({"rows": 0, "start": 0, "facet.limit": -1})))
        .respond_with(action_result(json!({
            "count": 3,
            "results": [],
            "search_facets": {
                "theme": {"title": "Theme", "items": [{"name": "HEAL", "display_name": "Health", "count": 3}]},
                "unlisted": {"title": "Unlisted", "items": []}
            }
        })))
        .expect(1)
        .mount(&rig.ckan)
        .await;

    let body = get(&rig.app, "/api/v1/filters").await.json();

    let filters = body.as_array().unwrap();
    let find = |key: &str| filters.iter().find(|f| f["key"] == key).unwrap_or_else(|| panic!("no filter {key}"));
    assert_eq!(find("theme")["group"], "MORE");
    assert_eq!(find("issued")["group"], "GENERAL", "a range filter that is not under more filters");
    assert_eq!(find("temporal_coverage")["group"], "MORE");
    assert_eq!(find("unlisted")["group"], "NO_GROUP");
    assert_eq!(find("modified")["type"], "DATETIME", "a configured range filter is there without a facet");
    assert_eq!(find("number_of_records")["type"], "NUMBER");
}

#[tokio::test]
async fn the_values_of_a_filter_are_the_items_of_its_facet() {
    let rig = rig().await;
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .and(body_partial_json(json!({"facet.field": "[\"theme\"]", "rows": 0, "facet.limit": -1})))
        .respond_with(action_result(json!({"count": 3, "results": [], "search_facets": {"theme": {"items": [
            {"name": "HEAL", "display_name": "Health", "count": 3}, {"name": "EDUC", "display_name": "Education", "count": 1}]}}})))
        .mount(&rig.ckan)
        .await;

    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .and(body_partial_json(json!({"facet.field": "[\"other\"]"})))
        .respond_with(action_result(json!({"count": 3, "results": [], "search_facets": {}})))
        .mount(&rig.ckan)
        .await;

    let values = get(&rig.app, "/api/v1/filters/theme/values").await.json();
    assert_eq!(
        values,
        json!([{"value": "HEAL", "label": "Health", "count": 3}, {"value": "EDUC", "label": "Education", "count": 1}])
    );

    let none = get(&rig.app, "/api/v1/filters/other/values").await.json();
    assert_eq!(none, json!([]));
}

// ---- values with one label ----

const LOC_ENGLISH: &str = "http://id.loc.gov/vocabulary/iso639-1/en";
const EU_ENGLISH: &str = "http://publications.europa.eu/resource/authority/language/ENG";
const EU_DUTCH: &str = "http://publications.europa.eu/resource/authority/language/NLD";

fn two_englishes() -> Value {
    json!({"count": 820, "results": [], "search_facets": {"language": {"title": "Language", "items": [
        {"name": LOC_ENGLISH, "display_name": "English", "count": 762},
        {"name": EU_ENGLISH, "display_name": "English", "count": 33},
        {"name": EU_DUTCH, "display_name": "Dutch", "count": 25}]},
        "theme": {"items": [{"name": "http://example.org/t", "display_name": "English", "count": 2}]}}})
}

/// The search of the filters and the datasets: it asks for facets. The count of a merged value does not.
struct AsksForFacets;

impl wiremock::Match for AsksForFacets {
    fn matches(&self, request: &wiremock::Request) -> bool {
        serde_json::from_slice::<Value>(&request.body).is_ok_and(|body| body.get("facet.field").is_some())
    }
}

async fn merged_values_mocks(ckan: &MockServer, count: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .and(AsksForFacets)
        .respond_with(action_result(two_englishes()))
        .mount(ckan)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{ACTION}enhanced_package_search")))
        .and(body_partial_json(json!({
            "rows": 0,
            "fq": format!("language:(\"{LOC_ENGLISH}\" OR \"{EU_ENGLISH}\")"),
        })))
        .respond_with(count)
        .mount(ckan)
        .await;
}

fn language_values(answer: &Answer) -> Vec<Value> {
    let body = answer.json();
    let facets = body.get("facets").unwrap_or(&body);
    let language = facets.as_array().unwrap().iter().find(|f| f["key"] == "language").unwrap();
    language["values"].as_array().unwrap().clone()
}

#[tokio::test]
async fn values_of_one_filter_with_one_label_are_one_value_counted_over_the_datasets() {
    let rig = rig().await;
    // 12 datasets have both of the English IRIs, so the datasets are fewer than the sum of 795
    merged_values_mocks(&rig.ckan, action_result(json!({"count": 783, "results": [], "search_facets": {}}))).await;

    let values = language_values(&get(&rig.app, "/api/v1/filters").await);

    assert_eq!(
        values,
        vec![
            json!({"value": format!("{LOC_ENGLISH} {EU_ENGLISH}"), "label": "English", "count": 783}),
            json!({"value": EU_DUTCH, "label": "Dutch", "count": 25}),
        ]
    );
}

#[tokio::test]
async fn the_same_label_in_another_filter_is_not_merged() {
    let rig = rig().await;
    merged_values_mocks(&rig.ckan, action_result(json!({"count": 783, "results": [], "search_facets": {}}))).await;

    let body = get(&rig.app, "/api/v1/filters").await.json();
    let theme = body.as_array().unwrap().iter().find(|f| f["key"] == "theme").unwrap();

    assert_eq!(theme["values"], json!([{"value": "http://example.org/t", "label": "English", "count": 2}]));
}

#[tokio::test]
async fn when_the_count_fails_a_merged_value_keeps_the_sum_of_its_parts() {
    let rig = rig().await;
    merged_values_mocks(&rig.ckan, ResponseTemplate::new(500)).await;

    let values = language_values(&get(&rig.app, "/api/v1/filters").await);

    assert_eq!(values[0]["count"], 795);
}

#[tokio::test]
async fn the_values_of_a_filter_merge_too() {
    let rig = rig().await;
    merged_values_mocks(&rig.ckan, action_result(json!({"count": 783, "results": [], "search_facets": {}}))).await;

    let values = get(&rig.app, "/api/v1/filters/language/values").await.json();

    assert_eq!(values[0], json!({"value": format!("{LOC_ENGLISH} {EU_ENGLISH}"), "label": "English", "count": 783}));
}

#[tokio::test]
async fn a_merged_value_selects_the_datasets_with_any_of_its_iris() {
    let rig = rig().await;
    let alternatives = format!("(\"{LOC_ENGLISH}\" OR \"{EU_ENGLISH}\")");
    // the portal sends AND with a facet, but two ticked values of one filter are alternatives
    search_mock(&rig.ckan, json!({"fq": format!("language:({alternatives} OR \"{EU_DUTCH}\")")})).await;

    let body = json!({"operator": "AND", "facets": [
        {"source": "ckan", "type": "DROPDOWN", "key": "language", "value": format!("{LOC_ENGLISH} {EU_ENGLISH}"), "operator": "="},
        {"source": "ckan", "type": "DROPDOWN", "key": "language", "value": EU_DUTCH, "operator": "="}]});
    let answer = search(&rig.app, &body.to_string()).await;

    assert_eq!(answer.status, StatusCode::OK);
}

// ---- around the API ----

#[tokio::test]
async fn health_does_not_need_ckan() {
    let rig = rig().await;

    let answer = get(&rig.app, "/health").await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json(), json!({"status": "UP"}));
    assert!(rig.ckan.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cors_lets_a_browser_send_the_trace_headers_and_read_the_request_id() {
    let rig = rig().await;
    show(&rig.ckan, "abc", package()).await;
    let preflight = Request::builder()
        .method("OPTIONS")
        .uri("/api/v1/datasets/search")
        .header("origin", "http://localhost:3000")
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", "content-type,traceparent,x-request-id")
        .body(Body::empty())
        .unwrap();

    let answer = send(&rig.app, preflight).await;

    assert_eq!(answer.headers["access-control-allow-origin"], "http://localhost:3000");
    let allowed = answer.headers["access-control-allow-headers"].to_str().unwrap().to_lowercase();
    assert!(allowed.contains("traceparent") && allowed.contains("x-request-id"), "{allowed}");

    let real =
        Request::get("/api/v1/datasets/abc").header("origin", "http://localhost:3000").body(Body::empty()).unwrap();
    let answer = send(&rig.app, real).await;
    assert_eq!(answer.headers["access-control-allow-origin"], "http://localhost:3000");
    assert!(answer.headers["access-control-expose-headers"].to_str().unwrap().contains("x-request-id"));
    assert!(answer.headers.contains_key("x-request-id"));
}

#[tokio::test]
async fn cors_matches_an_origin_that_is_set_with_a_closing_slash() {
    let ckan = MockServer::start().await;
    let config = Config {
        ckan_url: ckan.uri(),
        port: 0,
        default_language: None,
        cors_origins: vec!["https://catalogus.healthdata.nl/".to_string(), "https://other.example".to_string()],
        ckan_timeout: std::time::Duration::from_secs(5),
        query_fields: None,
        phrase_fields: None,
        help_texts: Default::default(),
        datasets: DatasetSettings::from_env(),
    };
    let app = app(config).unwrap();

    for origin in ["https://catalogus.healthdata.nl", "https://other.example"] {
        let answer = send(&app, Request::get("/health").header("origin", origin).body(Body::empty()).unwrap()).await;
        assert_eq!(answer.headers["access-control-allow-origin"], origin);
    }
    let other =
        send(&app, Request::get("/health").header("origin", "https://evil.example").body(Body::empty()).unwrap()).await;
    assert!(other.headers.get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn cors_allows_the_configured_origin_only() {
    let rig = rig().await;
    let preflight = |origin: &str| {
        Request::builder()
            .method("OPTIONS")
            .uri("/api/v1/datasets/search")
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "content-type,authorization")
            .body(Body::empty())
            .unwrap()
    };

    let allowed = send(&rig.app, preflight("http://localhost:3000")).await;
    assert_eq!(allowed.headers["access-control-allow-origin"], "http://localhost:3000");

    let other = send(&rig.app, preflight("http://evil.example")).await;
    assert!(other.headers.get("access-control-allow-origin").is_none());
}

// ---- the access log ----

mod access_log {
    use std::io::Write;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};

    use axum::extract::ConnectInfo;
    use tracing_subscriber::fmt::MakeWriter;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::EnvFilter;

    use healthri_discovery_service::observability::{IpMode, Observability};

    use super::*;

    /// Everything the service logs while a test runs.
    #[derive(Clone, Default)]
    struct Logged(Arc<Mutex<Vec<u8>>>);

    impl Write for Logged {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Logged {
        type Writer = Logged;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl Logged {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }

        /// The access log lines, as JSON.
        fn requests(&self) -> Vec<Value> {
            self.text()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}")))
                .filter(|line| line["event"] == "http.request")
                .collect()
        }

        fn only_request(&self) -> Value {
            let mut requests = self.requests();
            assert_eq!(requests.len(), 1, "one access log line expected: {}", self.text());
            requests.remove(0)
        }
    }

    fn capture() -> (Logged, tracing::subscriber::DefaultGuard) {
        let logged = Logged::default();
        let subscriber = tracing_subscriber::registry()
            .with(EnvFilter::new("info"))
            .with(healthri_discovery_service::observability::log_layer(true, logged.clone()));
        (logged, tracing::subscriber::set_default(subscriber))
    }

    async fn observed(observability: Observability) -> Rig {
        let ckan = MockServer::start().await;
        let config = Config {
            ckan_url: ckan.uri(),
            port: 0,
            default_language: Some("en-GB".to_string()),
            cors_origins: vec!["http://localhost:3000".to_string()],
            ckan_timeout: std::time::Duration::from_secs(5),
            query_fields: healthri_discovery_service::search::query_fields(None),
            phrase_fields: healthri_discovery_service::search::phrase_fields(None),
            help_texts: Default::default(),
            datasets: DatasetSettings::from_env(),
        };
        let app = healthri_discovery_service::app_with(config, observability).expect("the app builds");
        Rig { app, ckan }
    }

    async fn search_answer(ckan: &MockServer) {
        Mock::given(method("POST"))
            .and(path(format!("{ACTION}enhanced_package_search")))
            .respond_with(action_result(json!({"count": 0, "results": [], "search_facets": {}})))
            .mount(ckan)
            .await;
    }

    fn search_request() -> axum::http::request::Builder {
        Request::post("/api/v1/datasets/search").header("content-type", "application/json")
    }

    #[tokio::test]
    async fn a_request_is_logged_with_its_fields() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;
        let request = search_request()
            .header("x-request-id", "req-123")
            .header("x-forwarded-for", "198.51.100.7, 203.0.113.99")
            .header("user-agent", "curl/8.0")
            .header("origin", "http://localhost:3000")
            .header("accept-language", "nl-NL,nl;q=0.9")
            .body(Body::from(r#"{"query": "diabetes"}"#))
            .unwrap();

        let answer = send(&rig.app, request).await;

        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.headers["x-request-id"], "req-123");
        let line = logged.only_request();
        assert_eq!(line["level"], "INFO");
        assert_eq!(line["request_id"], "req-123");
        assert_eq!(line["method"], "POST");
        assert_eq!(line["route"], "/api/v1/datasets/search");
        assert_eq!(line["status"], 200);
        assert!(line["latency_ms"].as_f64().unwrap() >= 0.0);
        assert_eq!(line["client_ip"], "203.0.113.0", "the last entry of one trusted proxy, shortened");
        assert_eq!(line["user_agent"], "curl/8.0");
        assert_eq!(line["origin"], "http://localhost:3000");
        assert_eq!(line["accept_language"], "nl-NL,nl;q=0.9");
        assert_eq!(line["has_authorization"], false);
        assert_eq!(line["bytes"].as_u64().unwrap(), answer.body.len() as u64);
        assert_eq!(line["query_len"], 8);
        assert_eq!(line["query_hash"].as_str().unwrap().len(), 16);
    }

    #[tokio::test]
    async fn the_route_is_the_pattern_and_an_unknown_path_is_unmatched() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        show(&rig.ckan, "abc-123", package()).await;

        get(&rig.app, "/api/v1/datasets/abc-123?token=hunter2").await;
        get(&rig.app, "/wp-login.php").await;

        let lines = logged.requests();
        assert_eq!(lines[0]["route"], "/api/v1/datasets/{id_and_format}");
        assert_eq!(lines[1]["route"], "unmatched");
        assert_eq!(lines[1]["status"], 404);
        assert!(!logged.text().contains("abc-123"), "the dataset id of the path is not logged");
        assert!(!logged.text().contains("hunter2"), "the query string is not logged");
    }

    #[tokio::test]
    async fn a_request_id_is_made_when_none_is_given_or_it_is_not_safe_to_log() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;

        let plain = get(&rig.app, "/health").await;
        let unsafe_id = send(
            &rig.app,
            Request::get("/health").header("x-request-id", "a\"b} {\"event\":\"forged\"").body(Body::empty()).unwrap(),
        )
        .await;

        for answer in [&plain, &unsafe_id] {
            let id = answer.headers["x-request-id"].to_str().unwrap();
            assert_eq!(id.len(), 32);
            assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert_ne!(plain.headers["x-request-id"], unsafe_id.headers["x-request-id"]);
        assert!(!logged.text().contains("forged"));
    }

    #[tokio::test]
    async fn a_4xx_is_logged_at_warn_and_a_5xx_at_error() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        not_found(&rig.ckan, "missing").await;
        Mock::given(method("POST"))
            .and(path(format!("{ACTION}enhanced_package_search")))
            .respond_with(ResponseTemplate::new(500).set_body_json(json!({"success": false})))
            .mount(&rig.ckan)
            .await;

        assert_eq!(get(&rig.app, "/api/v1/datasets/missing").await.status, StatusCode::NOT_FOUND);
        assert_eq!(search(&rig.app, r#"{"query": "x"}"#).await.status, StatusCode::INTERNAL_SERVER_ERROR);

        let lines = logged.requests();
        assert_eq!((lines[0]["status"].as_u64(), lines[0]["level"].as_str()), (Some(404), Some("WARN")));
        assert_eq!((lines[1]["status"].as_u64(), lines[1]["level"].as_str()), (Some(500), Some("ERROR")));
        assert_eq!(lines[1]["query_len"], 1, "a search that fails is logged with its length too");
    }

    #[tokio::test]
    async fn secrets_and_the_search_text_are_not_logged() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;
        let request = Request::post("/api/v1/datasets/search?api_key=s3cr3t-in-the-query")
            .header("content-type", "application/json")
            .header("authorization", "Bearer s3cr3t-bearer-token")
            .header("cookie", "session=s3cr3t-cookie")
            .header("x-api-key", "s3cr3t-api-key")
            .body(Body::from(r#"{"query": "my s3cr3t search text", "filters": []}"#))
            .unwrap();

        send(&rig.app, request).await;
        send(
            &rig.app,
            Request::get("/api/v1/datasets/nothing.ttl?token=s3cr3t-in-the-query")
                .header("authorization", "Bearer s3cr3t-bearer-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await;

        let text = logged.text();
        assert!(!text.contains("s3cr3t"), "a secret reached the log: {text}");
        let line = &logged.requests()[0];
        assert_eq!(line["has_authorization"], true);
        assert_eq!(line["query_len"], "my s3cr3t search text".len());
        assert!(line.get("authorization").is_none() && line.get("cookie").is_none());
    }

    #[tokio::test]
    async fn a_failed_request_is_one_short_line_that_tells_what_went_wrong() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        not_found(&rig.ckan, "missing").await;

        get(&rig.app, "/api/v1/datasets/missing").await;

        assert_eq!(logged.text().lines().count(), 1, "{}", logged.text());
        let line = logged.only_request();
        assert_eq!(line["error"], "Dataset missing not found");
        assert!(line.get("message").is_none() && line.get("target").is_none() && line.get("origin").is_none());
    }

    #[tokio::test]
    async fn the_line_tells_how_many_calls_to_ckan_the_request_made() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;

        get(&rig.app, "/health").await;
        search(&rig.app, "{}").await;

        let lines = logged.requests();
        assert!(lines[0].get("ckan_calls").is_none() && lines[0].get("ckan_ms").is_none());
        assert!(lines[1]["ckan_calls"].as_u64().unwrap() >= 1);
        assert!(lines[1]["ckan_ms"].as_f64().unwrap() >= 0.0);
    }

    #[tokio::test]
    async fn an_answer_with_less_than_it_should_have_is_one_line_with_the_request_id() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;
        Mock::given(method("GET"))
            .and(path(format!("{ACTION}gdi_filter_help_texts_show")))
            .respond_with(ResponseTemplate::new(500).set_body_json(json!({"success": false})))
            .mount(&rig.ckan)
            .await;

        let answer = send(
            &rig.app,
            Request::get("/api/v1/filters").header("x-request-id", "req-deg").body(Body::empty()).unwrap(),
        )
        .await;

        assert_eq!(answer.status, StatusCode::OK);
        let degraded: Vec<Value> = logged
            .text()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["event"] == "degraded")
            .collect();
        assert_eq!(degraded.len(), 1, "{}", logged.text());
        assert_eq!(degraded[0]["request_id"], "req-deg");
        assert_eq!(degraded[0]["what"], "filter help texts");
        assert_eq!(degraded[0]["level"], "WARN");
    }

    #[tokio::test]
    async fn the_credentials_of_a_url_in_an_error_are_not_logged() {
        let (logged, _guard) = capture();
        let ckan = "http://user:s3cr3t@127.0.0.1:9";
        let config = Config {
            ckan_url: ckan.to_string(),
            port: 0,
            default_language: None,
            cors_origins: vec![],
            ckan_timeout: std::time::Duration::from_secs(1),
            query_fields: None,
            phrase_fields: None,
            help_texts: Default::default(),
            datasets: DatasetSettings::from_env(),
        };
        let app = healthri_discovery_service::app_with(config, Observability::default()).unwrap();

        let answer = search(&app, "{}").await;

        assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(logged.only_request()["error"].is_string());
        assert!(!logged.text().contains("s3cr3t"), "{}", logged.text());
    }

    #[tokio::test]
    async fn the_same_search_has_the_same_hash_whatever_its_case() {
        let (logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;

        search(&rig.app, r#"{"query": "Diabetes"}"#).await;
        search(&rig.app, r#"{"query": "  diabetes "}"#).await;
        search(&rig.app, r#"{"query": "asthma"}"#).await;

        let hashes: Vec<_> = logged.requests().iter().map(|l| l["query_hash"].as_str().unwrap().to_string()).collect();
        assert_eq!(hashes[0], hashes[1]);
        assert_ne!(hashes[0], hashes[2]);
    }

    #[tokio::test]
    async fn the_request_id_and_a_traceparent_go_on_to_ckan() {
        let (_logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;
        let trace = "4bf92f3577b34da6a3ce929d0e0e4736";

        let request = search_request()
            .header("x-request-id", "req-42")
            .header("traceparent", format!("00-{trace}-00f067aa0ba902b7-01"))
            .body(Body::from("{}"))
            .unwrap();
        send(&rig.app, request).await;

        let calls = rig.ckan.received_requests().await.unwrap();
        let call = calls.iter().find(|r| r.url.path().ends_with("enhanced_package_search")).unwrap();
        assert_eq!(call.headers["x-request-id"], "req-42");
        let traceparent = call.headers["traceparent"].to_str().unwrap().to_string();
        let parts: Vec<&str> = traceparent.split('-').collect();
        assert_eq!((parts[0], parts[1], parts[3]), ("00", trace, "01"), "the trace of the caller goes on");
        assert_eq!(parts[2].len(), 16);
        assert_ne!(parts[2], "00f067aa0ba902b7", "with a span of this service");
    }

    #[tokio::test]
    async fn a_traceparent_is_made_when_none_comes_in_and_a_bad_one_is_replaced() {
        let (_logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        search_answer(&rig.ckan).await;

        search(&rig.app, "{}").await;
        let bad = search_request().header("traceparent", "00-not-a-trace-01").body(Body::from("{}")).unwrap();
        send(&rig.app, bad).await;

        let calls = rig.ckan.received_requests().await.unwrap();
        assert!(calls.len() >= 2, "a search asks CKAN for more than the search: every call is correlated");
        for call in calls {
            let traceparent = call.headers["traceparent"].to_str().unwrap().to_string();
            let parts: Vec<&str> = traceparent.split('-').collect();
            assert_eq!((parts.len(), parts[0], parts[1].len(), parts[2].len(), parts[3]), (4, "00", 32, 16, "01"));
            assert!(call.headers.get("x-request-id").is_some());
        }
    }

    #[tokio::test]
    async fn the_calls_for_merged_filter_values_carry_the_request_id_too() {
        let (_logged, _guard) = capture();
        let rig = observed(Observability::default()).await;
        Mock::given(method("POST"))
            .and(path(format!("{ACTION}enhanced_package_search")))
            .respond_with(action_result(json!({"count": 1, "results": [], "search_facets": {
                "theme": {"title": "Theme", "items": [
                    {"name": "HEAL", "display_name": "Health", "count": 1},
                    {"name": "HEAL2", "display_name": "Health", "count": 1}]}}})))
            .mount(&rig.ckan)
            .await;

        send(&rig.app, Request::get("/api/v1/filters").header("x-request-id", "req-par").body(Body::empty()).unwrap())
            .await;

        let calls = rig.ckan.received_requests().await.unwrap();
        assert!(calls.len() > 1, "the equal labels are counted in calls of their own");
        assert!(calls.iter().all(|call| call.headers.get("x-request-id").is_some_and(|v| v == "req-par")));
    }

    #[tokio::test]
    async fn the_client_address_follows_the_settings() {
        let (logged, _guard) = capture();
        let peer: SocketAddr = "192.0.2.55:4000".parse().unwrap();
        let ask = |forwarded: Option<&str>| {
            let mut request = Request::get("/health");
            if let Some(forwarded) = forwarded {
                request = request.header("x-forwarded-for", forwarded);
            }
            let mut request = request.body(Body::empty()).unwrap();
            request.extensions_mut().insert(ConnectInfo(peer));
            request
        };

        let settings = |trusted_proxies, ip_mode| Observability { trusted_proxies, ip_mode, otel: false };
        for (observability, forwarded) in [
            (settings(1, IpMode::Truncate), Some("1.1.1.1, 2001:db8:1234:5678::9")),
            (settings(2, IpMode::Truncate), Some("1.1.1.1, 2001:db8:1234:5678::9")),
            (settings(0, IpMode::Truncate), Some("1.1.1.1")),
            (settings(1, IpMode::Truncate), None),
            (settings(3, IpMode::Truncate), Some("1.1.1.1")),
            (settings(1, IpMode::Full), Some("1.1.1.1")),
            (settings(1, IpMode::None), Some("1.1.1.1")),
            (settings(1, IpMode::Truncate), Some("not an address")),
        ] {
            let rig = observed(observability).await;
            send(&rig.app, ask(forwarded)).await;
        }

        let addresses: Vec<Value> = logged.requests().iter().map(|l| l["client_ip"].clone()).collect();
        assert_eq!(
            addresses,
            vec![
                json!("2001:db8:1234::"),
                json!("1.1.1.0"),
                json!("192.0.2.0"),
                json!("192.0.2.0"),
                json!("192.0.2.0"),
                json!("1.1.1.1"),
                Value::Null,
                json!("192.0.2.0"),
            ]
        );
    }
}

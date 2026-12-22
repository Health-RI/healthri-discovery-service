// SPDX-License-Identifier: Apache-2.0
//! What a search asks CKAN: the free text and the facets of the client turned into the Solr parameters of
//! `enhanced_package_search`.
//!
//! The rules are those of the Java discovery service this one replaces (`SolrQueryTextSanitizer`,
//! `SolrFuzzySearchQueryBuilder`, `SolrSortQueryNormalizer`, `CkanFacetsQueryBuilder`), so that a client gets the
//! same datasets for the same query.

use chrono::{DateTime, Duration, NaiveDate};

use crate::error::ApiError;
use crate::merge;
use crate::model::{DatasetSearchQuery, DatasetSearchQueryFacet};

const RESERVED_CHARACTERS: &str = "+-&|!(){}[]^~*?:\\/;";
const CKAN_SOURCE: &str = "ckan";
const TEMPORAL_COVERAGE_KEY: &str = "temporal_coverage";
const TYPICAL_AGE_KEY: &str = "typical_age";
const MIN_TYPICAL_AGE: &str = "min_typical_age";
const MAX_TYPICAL_AGE: &str = "max_typical_age";

const DATETIME: &str = "DATETIME";
const NUMBER: &str = "NUMBER";
const LOWER_OPERATORS: [&str; 2] = [">=", ">"];
const UPPER_OPERATORS: [&str; 2] = ["<=", "<"];
const EXACT_OPERATORS: [&str; 1] = ["="];

/// Backslash-escapes the characters Solr reads as query syntax, so free text matches literally.
/// Whitespace stays: escaping it would fuse the words of "colorectal cancer" into one term.
pub fn escape(query: &str) -> String {
    if query.trim().is_empty() {
        return query.to_string();
    }
    let mut escaped = String::with_capacity(query.len() * 2);
    for character in query.chars() {
        if RESERVED_CHARACTERS.contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// The Solr query parser CKAN is asked to read the free text with.
///
/// It has to be `edismax`. CKAN's default parser, `dismax`, has no fuzzy operator: it takes `cancer~1` as the word
/// `cancer` plus a stray token `1`, which the query matches OR-wise, so every dataset that has a `1` anywhere in its
/// text (nearly all of them) is a hit and a word nobody wrote, such as `xyzzyq~1`, finds most of the catalogue.
/// `edismax` keeps the field weights and `mm` of CKAN and reads `~1` as a real edit distance. The text is escaped
/// before it is sent, so the user cannot add other operators with it.
pub const TEXT_QUERY_PARSER: &str = "edismax";

/// The fields the free text is searched in, with their weights (Solr's `qf`), when `SEARCH_QUERY_FIELDS` is not set.
///
/// These are the properties of the dataset that the property list of the Health-RI model 2.1.0 marks as searchable. The
/// weights are the ones the portal had (title and health condition of interest 10, the keywords and the domain of the
/// data 8, the anatomical location and the measurement technique 7, the description 5, the theme 4, the publisher 2); a
/// searchable property that had none weighs 1. The catch-all field `text` is not searched: a property that is not in the
/// list (a distribution, an access service, a dataset series, an access right) is not found by the free text.
///
/// The `search_*` fields are tokenised fields the CKAN extension fills while it indexes (the `solr: {search: ...}`
/// mark of a property in the schema): the text of the property in every language and, for a term such as a SNOMED
/// concept or an EDAM topic, its labels in every language. `title` and `notes` are CKAN's own text fields of the
/// main language; the `search_title_translated` and `search_notes_translated` fields hold every language.
pub const DEFAULT_QUERY_FIELDS: &str = "title^10 search_title_translated^10 search_health_condition_of_interest^10 \
    search_tags_translated^8 search_has_topic^8 search_anatomical_location_covered^7 \
    search_measurement_technique^7 notes^5 search_notes_translated^5 search_theme^4 search_publisher^2 \
    search_alternative_title search_code_values search_coding_system search_health_theme search_identifier \
    search_in_series search_creator search_contact search_qualified_attribution search_provenance";

/// The value of `SEARCH_QUERY_FIELDS` that leaves the fields and weights to CKAN (`name^4 title^4 tags^2 groups^2 text`).
pub const CKAN_QUERY_FIELDS: &str = "ckan";

/// The `qf` to send for the free text: `None` leaves it to CKAN, `Some` is a list of `field` or `field^weight`
/// separated by spaces. Not set or empty gives [`DEFAULT_QUERY_FIELDS`]; a list that is not one is logged and replaced
/// by the default as well, so a typo in the setting cannot take the search down.
pub fn query_fields(setting: Option<&str>) -> Option<String> {
    field_list("SEARCH_QUERY_FIELDS", setting, DEFAULT_QUERY_FIELDS, CKAN_QUERY_FIELDS)
}

/// The fields a phrase of the free text is boosted in, with their weights, when `SEARCH_PHRASE_FIELDS` is not set.
///
/// A dataset whose title, keywords or description holds the words the user typed next to each other, in that order,
/// ranks above one that has them far apart. Twice the weights of [`DEFAULT_QUERY_FIELDS`], for the properties whose
/// values are phrases (a title, a keyword such as "blood pressure", a label such as "Myocardial infarction", the name
/// of a publisher such as "Erasmus MC"). Not the theme, whose values are IRIs of a short list, and not `text`, which
/// holds everything. The other agents (creator, contact point) join when they have a `search_` field of their own.
pub const DEFAULT_PHRASE_FIELDS: &str = "title^20 search_title_translated^20 search_health_condition_of_interest^20 \
    search_tags_translated^16 search_has_topic^16 search_anatomical_location_covered^14 \
    search_measurement_technique^14 notes^10 search_notes_translated^10 search_publisher^4 search_creator^2 \
    search_contact^2 search_qualified_attribution^2 search_in_series^2";

/// The value of `SEARCH_PHRASE_FIELDS` that turns the phrase boost off.
pub const NO_PHRASE_FIELDS: &str = "none";

/// The fields of the phrase boost: `None` is no boost. Not set or empty gives [`DEFAULT_PHRASE_FIELDS`]; a list that
/// is not one is logged and replaced by the default.
pub fn phrase_fields(setting: Option<&str>) -> Option<String> {
    field_list("SEARCH_PHRASE_FIELDS", setting, DEFAULT_PHRASE_FIELDS, NO_PHRASE_FIELDS)
}

fn field_list(name: &str, setting: Option<&str>, default: &str, off: &str) -> Option<String> {
    let default = || Some(default.split_whitespace().collect::<Vec<_>>().join(" "));
    let setting = match setting.map(str::trim) {
        None | Some("") => return default(),
        Some(setting) => setting,
    };
    if setting.eq_ignore_ascii_case(off) {
        return None;
    }
    let valid = setting.split_whitespace().all(|entry| {
        let (field, weight) = match entry.split_once('^') {
            Some((field, weight)) => (field, Some(weight)),
            None => (entry, None),
        };
        !field.is_empty()
            && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            && weight.is_none_or(|w| w.parse::<f32>().is_ok_and(|w| w.is_finite() && w >= 0.0))
    });
    if valid {
        Some(setting.split_whitespace().collect::<Vec<_>>().join(" "))
    } else {
        tracing::error!("{name} is not a list of field or field^weight, the default is used: {setting}");
        default()
    }
}

/// The most words of a query that are asked for as a phrase: a pasted paragraph is not a phrase anybody wrote.
const MAX_PHRASE_WORDS: usize = 10;

/// The query CKAN gets for the free text: every word as the word and as a typo of it ([`apply_fuzzy`]) and, when
/// there are two or more words and `phrase_fields` is set, the words as a phrase in those fields.
///
/// The phrase is added to the query itself, not as Solr's `pf`: CKAN does not pass `pf` (or `bq`) on, and Solr would
/// build the phrase from the query text, which here holds the fuzzy forms. The phrase clauses are alternatives
/// (`OR`) of the words: a dataset that has the phrase in a field has the words in that field, so they match nothing
/// more, they only add to the score of the dataset. The whole is one group: CKAN sends `mm`, which Solr applies to
/// the clauses at the top of the query, and with the phrases as extra clauses it would ask for two of three.
pub fn free_text_query(text: &str, phrase_fields: Option<&str>) -> String {
    let words = apply_fuzzy(&escape(text));
    let Some(fields) = phrase_fields else { return words };
    let typed: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    if typed.len() < 2 || typed.len() > MAX_PHRASE_WORDS {
        return words;
    }
    let phrase = typed.join(" ");
    let clauses: Vec<String> = fields
        .split_whitespace()
        .map(|entry| match entry.split_once('^') {
            Some((field, weight)) => format!("{field}:\"{phrase}\"^{weight}"),
            None => format!("{entry}:\"{phrase}\""),
        })
        .collect();
    if clauses.is_empty() {
        return words;
    }
    format!("(({words}) OR {})", clauses.join(" OR "))
}

/// Makes each term match as the word and as a typo of it: `cancer` becomes `(cancer OR cancer~1)`, a quarter of the
/// length of the term in edits, at most two, over its real length (the escaping backslashes do not count).
///
/// The fuzzy half alone is not enough. Solr does not analyse a fuzzy term, it compares the raw text with the stored
/// terms, and the stored terms are stemmed: `genomics~2` is three edits from the stem `genom` and finds nothing, though
/// the plain word does. The plain word is therefore always part of the query. Numbers, short terms and what is
/// inside a quoted phrase stay as they are.
pub fn apply_fuzzy(query: &str) -> String {
    if query.trim().is_empty() {
        return query.to_string();
    }
    let is_space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\x0B' | '\x0C' | '\r');
    let mut result = String::with_capacity(query.len() * 2 + 8);
    let mut term = String::new();
    let mut in_phrase = false;
    for character in query.chars() {
        if is_space(character) {
            emit_term(&term, &mut in_phrase, &mut result);
            term.clear();
            result.push(character);
        } else {
            term.push(character);
        }
    }
    emit_term(&term, &mut in_phrase, &mut result);
    result
}

/// One term of the query, as it is sent: with its fuzzy alternative unless it is part of a quoted phrase.
fn emit_term(term: &str, in_phrase: &mut bool, result: &mut String) {
    if term.is_empty() {
        return;
    }
    let quotes = term.matches('"').count();
    let exact = *in_phrase || quotes > 0;
    if quotes % 2 == 1 {
        *in_phrase = !*in_phrase;
    }
    let suffix = if exact { String::new() } else { fuzzy_suffix(term) };
    if suffix.is_empty() {
        result.push_str(term);
    } else {
        result.push_str(&format!("({term} OR {term}{suffix})"));
    }
}

fn fuzzy_suffix(term: &str) -> String {
    if term.chars().all(char::is_numeric) {
        return String::new();
    }
    let mut length = 0;
    let mut characters = term.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' {
            if let Some(escaped) = characters.next() {
                length += escaped.len_utf16();
                continue;
            }
        }
        length += character.len_utf16();
    }
    let edits = (length * 25 / 100).min(2);
    if edits > 0 {
        format!("~{edits}")
    } else {
        String::new()
    }
}

/// Puts the `score` clause of a sort where relevance and the other criteria agree: after `title_string`, else
/// before `metadata_modified`, else first.
pub fn normalize_sort(sort: &str) -> String {
    if sort.trim().is_empty() {
        return sort.to_string();
    }
    let mut clauses: Vec<String> =
        sort.split(',').map(str::trim).filter(|clause| !clause.is_empty()).map(String::from).collect();
    let score = match index_of_field(&clauses, "score") {
        Some(index) => clauses.remove(index),
        None => "score desc".to_string(),
    };
    if let Some(index) = index_of_field(&clauses, "title_string") {
        clauses.insert(index + 1, score);
    } else if let Some(index) = index_of_field(&clauses, "metadata_modified") {
        clauses.insert(index, score);
    } else {
        clauses.insert(0, score);
    }
    clauses.join(", ")
}

fn index_of_field(clauses: &[String], field: &str) -> Option<usize> {
    clauses.iter().position(|clause| clause.split_whitespace().next() == Some(field))
}

/// The facets of the query that CKAN answers, as the `fq` of Solr: one clause per key, joined with `AND`; the
/// values of a key are joined with `OR`.
///
/// The `operator` of the query is not used: the Java service joins the values of one key with it, and the portal sends
/// `AND` as soon as there is a text and a facet, so two ticked boxes of one filter would narrow the result instead of
/// widening it. Within a filter the choice is any of the values; between filters it is all of them.
pub fn facet_query(query: &DatasetSearchQuery) -> String {
    let operator = " OR ";
    let mut keys: Vec<&str> = Vec::new();
    for facet in ckan_facets(query) {
        let key = facet.key.as_deref().unwrap_or_default();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.iter()
        .filter_map(|key| {
            let facets: Vec<&DatasetSearchQueryFacet> =
                ckan_facets(query).filter(|facet| facet.key.as_deref() == Some(*key)).collect();
            clause(key, &facets, operator)
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn ckan_facets(query: &DatasetSearchQuery) -> impl Iterator<Item = &DatasetSearchQueryFacet> {
    query.facets.iter().filter(|facet| {
        facet.source.as_deref() == Some(CKAN_SOURCE) && facet.key.as_deref().is_some_and(|key| !key.trim().is_empty())
    })
}

fn clause(key: &str, facets: &[&DatasetSearchQueryFacet], operator: &str) -> Option<String> {
    if let Some(range) = date_time_clause(key, facets).or_else(|| number_clause(key, facets)) {
        return Some(range);
    }
    let values: Vec<String> = facets
        .iter()
        .filter(|facet| !matches!(facet.r#type.as_deref(), Some(DATETIME) | Some(NUMBER)))
        .filter_map(|facet| facet.value.as_deref())
        .filter(|value| !value.trim().is_empty())
        .map(|value| {
            // a value merged by `merge` is any of its IRIs
            match merge::values_of(value.trim()).as_slice() {
                [_] => format!("\"{value}\""),
                several => {
                    format!("({})", several.iter().map(|iri| format!("\"{iri}\"")).collect::<Vec<_>>().join(" OR "))
                }
            }
        })
        .collect();
    if values.is_empty() {
        None
    } else {
        Some(format!("{key}:({})", values.join(operator)))
    }
}

fn is_blank(value: &str) -> bool {
    value.trim().is_empty()
}

/// The facet with the first of the operators, among those with a value.
fn facet_with<'a>(facets: &[&'a DatasetSearchQueryFacet], operators: &[&str]) -> Option<&'a DatasetSearchQueryFacet> {
    facets.iter().copied().find(|facet| {
        facet.operator.as_deref().is_some_and(|operator| operators.contains(&operator))
            && facet.value.as_deref().is_some_and(|value| !is_blank(value))
    })
}

fn value_with(facets: &[&DatasetSearchQueryFacet], operators: &[&str]) -> Option<String> {
    facet_with(facets, operators).and_then(|facet| facet.value.as_deref()).map(|value| value.trim().to_string())
}

// ---- datetimes ----

struct Bound {
    value: String,
    inclusive: bool,
}

struct DayRange {
    start: String,
    end_exclusive: String,
}

/// `YYYY-MM-DD` as the day it names: from midnight UTC up to, not including, the midnight after.
fn day_range(value: &str) -> Option<DayRange> {
    let value = value.trim();
    if value.len() != 10 {
        return None;
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    let midnight = |date: NaiveDate| format!("{}T00:00:00Z", date.format("%Y-%m-%d"));
    Some(DayRange { start: midnight(date), end_exclusive: midnight(date + Duration::days(1)) })
}

fn lower_bound(facet: &DatasetSearchQueryFacet) -> Bound {
    let value = facet.value.as_deref().unwrap_or_default().trim().to_string();
    let day = day_range(&value);
    if facet.operator.as_deref() == Some(">") {
        return match day {
            Some(day) => Bound { value: day.end_exclusive, inclusive: true },
            None => Bound { value, inclusive: false },
        };
    }
    match day {
        Some(day) => Bound { value: day.start, inclusive: true },
        None => Bound { value, inclusive: true },
    }
}

fn upper_bound(facet: &DatasetSearchQueryFacet) -> Bound {
    let value = facet.value.as_deref().unwrap_or_default().trim().to_string();
    let day = day_range(&value);
    if facet.operator.as_deref() == Some("<") {
        return match day {
            Some(day) => Bound { value: day.start, inclusive: false },
            None => Bound { value, inclusive: false },
        };
    }
    match day {
        Some(day) => Bound { value: day.end_exclusive, inclusive: false },
        None => Bound { value, inclusive: true },
    }
}

fn date_time_clause(key: &str, facets: &[&DatasetSearchQueryFacet]) -> Option<String> {
    // The temporal coverage is not an `fq`: CKAN reads `ext_temporal_min` and `ext_temporal_max` and applies an
    // intersection with its own range field.
    if key == TEMPORAL_COVERAGE_KEY {
        return None;
    }
    let facets: Vec<&DatasetSearchQueryFacet> =
        facets.iter().copied().filter(|facet| facet.r#type.as_deref() == Some(DATETIME)).collect();
    if facets.is_empty() {
        return None;
    }
    let lower = facet_with(&facets, &LOWER_OPERATORS).map(lower_bound);
    let upper = facet_with(&facets, &UPPER_OPERATORS).map(upper_bound);
    let exact = value_with(&facets, &EXACT_OPERATORS);

    if lower.is_some() || upper.is_some() {
        let start_boundary = if lower.as_ref().is_some_and(|bound| !bound.inclusive) { "{" } else { "[" };
        let end_boundary = if upper.as_ref().is_some_and(|bound| !bound.inclusive) { "}" } else { "]" };
        let quoted = |bound: &Option<Bound>| match bound {
            Some(bound) => format!("\"{}\"", bound.value),
            None => "*".to_string(),
        };
        return Some(format!("{key}:{start_boundary}{} TO {}{end_boundary}", quoted(&lower), quoted(&upper)));
    }
    let exact = exact?;
    Some(match day_range(&exact) {
        Some(day) => format!("{key}:[\"{}\" TO \"{}\"}}", day.start, day.end_exclusive),
        None => format!("{key}:(\"{exact}\")"),
    })
}

/// The bounds of the temporal coverage the client asks for, to be passed to CKAN as `ext_temporal_min` and
/// `ext_temporal_max`.
pub fn temporal_coverage_bounds(query: &DatasetSearchQuery) -> Result<(Option<String>, Option<String>), ApiError> {
    let facets: Vec<&DatasetSearchQueryFacet> = ckan_facets(query)
        .filter(|facet| facet.key.as_deref() == Some(TEMPORAL_COVERAGE_KEY))
        .filter(|facet| facet.r#type.as_deref() == Some(DATETIME))
        .collect();
    if facets.is_empty() {
        return Ok((None, None));
    }
    let lower = facet_with(&facets, &LOWER_OPERATORS);
    let upper = facet_with(&facets, &UPPER_OPERATORS);
    let exact = facet_with(&facets, &EXACT_OPERATORS);

    if lower.is_none() && upper.is_none() {
        if let Some(exact) = exact {
            let value = lower_bound(exact).value;
            return Ok((Some(value.clone()), Some(value)));
        }
    }
    let min = lower.map(|facet| lower_bound(facet).value);
    let max = upper.map(|facet| upper_bound(facet).value);
    if let (Some(min), Some(max)) = (&min, &max) {
        let parse = |value: &str| {
            DateTime::parse_from_rfc3339(value)
                .map_err(|error| ApiError::Upstream(format!("Text '{value}' could not be parsed: {error}")))
        };
        if parse(min)? > parse(max)? {
            return Err(ApiError::InvalidFacet(
                "temporal_coverage: min date must be equal to or smaller than max date".into(),
            ));
        }
    }
    Ok((min, max))
}

// ---- numbers ----

fn number_clause(key: &str, facets: &[&DatasetSearchQueryFacet]) -> Option<String> {
    let facets: Vec<&DatasetSearchQueryFacet> =
        facets.iter().copied().filter(|facet| facet.r#type.as_deref() == Some(NUMBER)).collect();
    if key == TYPICAL_AGE_KEY {
        return typical_age_clause(&facets);
    }
    let lower = value_with(&facets, &LOWER_OPERATORS);
    let upper = value_with(&facets, &UPPER_OPERATORS);
    let exact = value_with(&facets, &EXACT_OPERATORS);
    number_condition(key, lower, upper, exact)
}

fn number_condition(key: &str, lower: Option<String>, upper: Option<String>, exact: Option<String>) -> Option<String> {
    if lower.is_some() || upper.is_some() {
        let boundary = |value: &Option<String>| value.clone().filter(|v| !is_blank(v)).unwrap_or_else(|| "*".into());
        return Some(format!("{key}:[{} TO {}]", boundary(&lower), boundary(&upper)));
    }
    exact.map(|exact| format!("{key}:({exact})"))
}

/// The typical age of a dataset is a range: it matches when it overlaps the range asked for, so the lower bound of
/// the search is compared with the upper end of the dataset and the other way round.
fn typical_age_clause(facets: &[&DatasetSearchQueryFacet]) -> Option<String> {
    let lower = value_with(facets, &[">", ">="]);
    let upper = value_with(facets, &["<=", "<"]);
    match (&lower, &upper) {
        (Some(_), None) => {
            let (lower, upper, exact) = number_values(facets);
            number_condition(MAX_TYPICAL_AGE, lower, upper, exact)
        }
        (None, Some(_)) => {
            let (lower, upper, exact) = number_values(facets);
            number_condition(MIN_TYPICAL_AGE, lower, upper, exact)
        }
        _ => {
            let clauses: Vec<String> = [
                upper.and_then(|upper| number_condition(MIN_TYPICAL_AGE, None, Some(upper), None)),
                lower.and_then(|lower| number_condition(MAX_TYPICAL_AGE, Some(lower), None, None)),
            ]
            .into_iter()
            .flatten()
            .collect();
            if clauses.is_empty() {
                None
            } else {
                Some(clauses.join(" AND "))
            }
        }
    }
}

fn number_values(facets: &[&DatasetSearchQueryFacet]) -> (Option<String>, Option<String>, Option<String>) {
    (value_with(facets, &LOWER_OPERATORS), value_with(facets, &UPPER_OPERATORS), value_with(facets, &EXACT_OPERATORS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facet(key: &str, kind: &str, operator: &str, value: &str) -> DatasetSearchQueryFacet {
        DatasetSearchQueryFacet {
            source: Some("ckan".into()),
            r#type: Some(kind.into()),
            key: Some(key.into()),
            value: Some(value.into()),
            operator: Some(operator.into()),
            entries: vec![],
        }
    }

    fn query(facets: Vec<DatasetSearchQueryFacet>) -> DatasetSearchQuery {
        DatasetSearchQuery { facets, ..Default::default() }
    }

    #[test]
    fn escapes_reserved_characters_but_not_spaces() {
        assert_eq!(escape("colorectal cancer"), "colorectal cancer");
        assert_eq!(escape("a:b (c)"), "a\\:b \\(c\\)");
        assert_eq!(escape("  "), "  ");
    }

    #[test]
    fn the_query_fields_default_to_the_weights_of_the_model() {
        let fields = query_fields(None).unwrap();
        assert!(fields.starts_with("title^10 search_title_translated^10 search_health_condition_of_interest^10"));
        // the catch-all field is not searched: only the properties the property list marks as searchable
        assert!(!fields.split_whitespace().any(|field| field == "text"));
        for weighted in ["search_theme^4", "search_publisher^2", "notes^5"] {
            assert!(fields.split_whitespace().any(|field| field == weighted), "{weighted}");
        }
        // a searchable property that had no weight weighs 1: it is listed without one
        for plain in [
            "search_creator",
            "search_contact",
            "search_in_series",
            "search_qualified_attribution",
            "search_identifier",
        ] {
            assert!(fields.split_whitespace().any(|field| field == plain), "{plain}");
        }
        assert!(!fields.contains("  "), "one space between the entries");
        assert_eq!(query_fields(Some("  ")), query_fields(None));
    }

    #[test]
    fn the_query_fields_can_be_set_or_left_to_ckan() {
        assert_eq!(query_fields(Some("title^3  text")), Some("title^3 text".to_string()));
        assert_eq!(query_fields(Some("search_a.b^0.5 text")), Some("search_a.b^0.5 text".to_string()));
        assert_eq!(query_fields(Some("ckan")), None);
        assert_eq!(query_fields(Some("CKAN")), None);
    }

    #[test]
    fn a_list_of_query_fields_that_is_not_one_gives_the_default() {
        for bad in ["title^", "title^x", "title^-1", "^3", "title^3 te:xt", "title^1;rm", "title^NaN", "a b^c"] {
            assert_eq!(query_fields(Some(bad)), query_fields(None), "{bad}");
        }
    }

    #[test]
    fn the_plain_word_stays_in_the_query_because_solr_does_not_stem_a_fuzzy_term() {
        assert!(apply_fuzzy("genomics").starts_with("(genomics OR "));
    }

    #[test]
    fn a_quoted_phrase_is_left_as_it_is() {
        assert_eq!(apply_fuzzy("\"heart failure\""), "\"heart failure\"");
        assert_eq!(
            apply_fuzzy("cancer \"heart failure\" registry"),
            "(cancer OR cancer~1) \"heart failure\" (registry OR registry~2)"
        );
        assert_eq!(apply_fuzzy("\"heart failure"), "\"heart failure", "an open phrase stays open to the end");
        assert_eq!(apply_fuzzy("\"a\" cancer"), "\"a\" (cancer OR cancer~1)");
    }

    #[test]
    fn fuzzy_edits_follow_the_unescaped_length() {
        assert_eq!(apply_fuzzy("cancer"), "(cancer OR cancer~1)");
        assert_eq!(apply_fuzzy("colorectal cancer"), "(colorectal OR colorectal~2) (cancer OR cancer~1)");
        assert_eq!(apply_fuzzy("rna 2024"), "rna 2024");
        assert_eq!(apply_fuzzy("a\\:b"), "a\\:b");
        assert_eq!(apply_fuzzy(" cancer  "), " (cancer OR cancer~1)  ");
    }

    #[test]
    fn sort_gets_score_at_the_right_place() {
        assert_eq!(normalize_sort("title_string asc"), "title_string asc, score desc");
        assert_eq!(normalize_sort("metadata_modified desc"), "score desc, metadata_modified desc");
        assert_eq!(normalize_sort("name asc"), "score desc, name asc");
        assert_eq!(normalize_sort("metadata_modified desc, score asc"), "score asc, metadata_modified desc");
        assert_eq!(normalize_sort(""), "");
    }

    #[test]
    fn values_of_a_key_are_any_of_them_whatever_the_operator_of_the_query() {
        let mut query = query(vec![
            facet("theme", "DROPDOWN", "=", "a"),
            facet("theme", "DROPDOWN", "=", "b"),
            facet("tags", "DROPDOWN", "=", "x"),
        ]);
        assert_eq!(facet_query(&query), "theme:(\"a\" OR \"b\") AND tags:(\"x\")");
        // the portal sends AND as soon as there is a text and a facet: the values of one filter stay alternatives
        query.operator = Some("AND".into());
        assert_eq!(facet_query(&query), "theme:(\"a\" OR \"b\") AND tags:(\"x\")");
    }

    #[test]
    fn facets_of_other_sources_and_blank_values_are_left_out() {
        let mut other = facet("theme", "DROPDOWN", "=", "a");
        other.source = Some("beacon".into());
        let blank = facet("tags", "DROPDOWN", "=", "  ");
        assert_eq!(facet_query(&query(vec![other, blank])), "");
    }

    #[test]
    fn dates_become_ranges() {
        let q = query(vec![
            facet("modified", "DATETIME", ">=", "2024-01-02"),
            facet("modified", "DATETIME", "<", "2025-01-01"),
        ]);
        assert_eq!(facet_query(&q), "modified:[\"2024-01-02T00:00:00Z\" TO \"2025-01-01T00:00:00Z\"}");
        let q = query(vec![facet("modified", "DATETIME", ">", "2024-01-02")]);
        assert_eq!(facet_query(&q), "modified:[\"2024-01-03T00:00:00Z\" TO *]");
        let q = query(vec![facet("modified", "DATETIME", "<=", "2024-01-02T10:00:00Z")]);
        assert_eq!(facet_query(&q), "modified:[* TO \"2024-01-02T10:00:00Z\"]");
        let q = query(vec![facet("modified", "DATETIME", "=", "2024-01-02")]);
        assert_eq!(facet_query(&q), "modified:[\"2024-01-02T00:00:00Z\" TO \"2024-01-03T00:00:00Z\"}");
    }

    #[test]
    fn numbers_become_ranges() {
        let q = query(vec![
            facet("number_of_records", "NUMBER", ">=", "5"),
            facet("number_of_records", "NUMBER", "<=", "9"),
        ]);
        assert_eq!(facet_query(&q), "number_of_records:[5 TO 9]");
        let q = query(vec![facet("number_of_records", "NUMBER", "=", "7")]);
        assert_eq!(facet_query(&q), "number_of_records:(7)");
    }

    #[test]
    fn typical_age_asks_for_an_overlap() {
        let both = query(vec![facet("typical_age", "NUMBER", ">=", "18"), facet("typical_age", "NUMBER", "<=", "65")]);
        assert_eq!(facet_query(&both), "min_typical_age:[* TO 65] AND max_typical_age:[18 TO *]");
        let lower = query(vec![facet("typical_age", "NUMBER", ">=", "18")]);
        assert_eq!(facet_query(&lower), "max_typical_age:[18 TO *]");
        let upper = query(vec![facet("typical_age", "NUMBER", "<", "65")]);
        assert_eq!(facet_query(&upper), "min_typical_age:[* TO 65]");
    }

    #[test]
    fn temporal_coverage_goes_to_the_extension_parameters() {
        let q = query(vec![
            facet("temporal_coverage", "DATETIME", ">=", "2020-01-01"),
            facet("temporal_coverage", "DATETIME", "<=", "2020-12-31"),
        ]);
        assert_eq!(facet_query(&q), "");
        let (min, max) = temporal_coverage_bounds(&q).unwrap();
        assert_eq!(min.as_deref(), Some("2020-01-01T00:00:00Z"));
        assert_eq!(max.as_deref(), Some("2021-01-01T00:00:00Z"));

        let exact = query(vec![facet("temporal_coverage", "DATETIME", "=", "2020-05-05")]);
        let (min, max) = temporal_coverage_bounds(&exact).unwrap();
        assert_eq!(min, max);
    }

    #[test]
    fn temporal_coverage_with_min_after_max_is_refused() {
        let q = query(vec![
            facet("temporal_coverage", "DATETIME", ">=", "2022-01-01"),
            facet("temporal_coverage", "DATETIME", "<=", "2020-12-31"),
        ]);
        assert!(matches!(temporal_coverage_bounds(&q), Err(ApiError::InvalidFacet(_))));
    }
}

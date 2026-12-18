# SPDX-License-Identifier: Apache-2.0
"""The search requests that tools/parity.py sends to both services. A case is (label, body).

The facet values are those of the test catalogue; change them to values of the catalogue under test."""

RIGHTS = "http://publications.europa.eu/resource/authority/access-right/RESTRICTED"
THEME = "http://publications.europa.eu/resource/authority/data-theme/HEAL"


def facet(key, value, kind="DROPDOWN", operator="=", source="ckan"):
    return {"source": source, "type": kind, "key": key, "value": value, "operator": operator}


CASES = [
    ("empty body", {}),
    ("no beacon", {"includeBeacon": False}),
    ("page 1", {"rows": 5, "start": 0}),
    ("page 2", {"rows": 5, "start": 5}),
    ("no rows", {"rows": 0}),
    ("free text", {"query": "epidemiology"}),
    ("free text with typo", {"query": "epidemiolgy"}),
    ("free text two words", {"query": "health data"}),
    ("free text with solr syntax", {"query": "a:b (c) -d"}),
    ("free text number", {"query": "2024"}),
    ("free text no match", {"query": "zzzzqqqq"}),
    ("sort title", {"sort": "title_string asc", "rows": 10}),
    ("sort modified", {"sort": "metadata_modified desc", "rows": 10}),
    ("sort score only", {"sort": "score asc", "rows": 10}),
    ("sort blank", {"sort": "", "rows": 10}),
    ("facet access rights", {"facets": [facet("access_rights", RIGHTS)]}),
    ("facet theme and tags or", {"facets": [facet("theme", THEME), facet("tags", "epidemiology"), facet("tags", "COVID-19")]}),
    ("facet tags and", {"operator": "AND", "facets": [facet("tags", "epidemiology"), facet("tags", "COVID-19")]}),
    ("facet other source", {"facets": [facet("access_rights", RIGHTS, source="beacon")]}),
    ("facet blank value", {"facets": [facet("tags", "  ")]}),
    ("facet publisher", {"facets": [facet("publisher_name", "Example Publisher")]}),
    ("facet series title", {"facets": [facet("vocab_in_series_title", "IOP1_Partoffs")]}),
    ("facet and text", {"query": "epidemiology", "facets": [facet("theme", THEME)]}),
    ("modified from day", {"facets": [facet("modified", "2025-01-01", "DATETIME", ">=")]}),
    ("modified after day", {"facets": [facet("modified", "2025-01-01", "DATETIME", ">")]}),
    ("modified before day", {"facets": [facet("modified", "2026-01-01", "DATETIME", "<")]}),
    ("modified until day", {"facets": [facet("modified", "2026-01-01", "DATETIME", "<=")]}),
    ("modified between", {"facets": [facet("modified", "2025-01-01", "DATETIME", ">="), facet("modified", "2026-06-01", "DATETIME", "<=")]}),
    ("modified exact day", {"facets": [facet("modified", "2026-12-11", "DATETIME", "=")]}),
    ("modified from instant", {"facets": [facet("modified", "2025-01-01T10:00:00Z", "DATETIME", ">")]}),
    ("number of records exact", {"facets": [facet("number_of_records", "123", "NUMBER", "=")]}),
    ("number of records range", {"facets": [facet("number_of_records", "1", "NUMBER", ">="), facet("number_of_records", "500", "NUMBER", "<")]}),
    ("number of records lower", {"facets": [facet("number_of_records", "200", "NUMBER", ">")]}),
    ("temporal coverage range", {"facets": [facet("temporal_coverage", "2000-01-01", "DATETIME", ">="), facet("temporal_coverage", "2030-01-01", "DATETIME", "<=")]}),
    ("temporal coverage exact", {"facets": [facet("temporal_coverage", "2020-05-05", "DATETIME", "=")]}),
    ("temporal coverage wrong order", {"facets": [facet("temporal_coverage", "2022-01-01", "DATETIME", ">="), facet("temporal_coverage", "2020-01-01", "DATETIME", "<=")]}),
    ("typical age", {"facets": [facet("typical_age", "18", "NUMBER", ">="), facet("typical_age", "65", "NUMBER", "<=")]}),
    ("several facets", {"query": "health", "rows": 3, "sort": "title_string asc", "operator": "AND", "facets": [facet("theme", THEME), facet("access_rights", RIGHTS), facet("modified", "2024-01-01", "DATETIME", ">=")]}),
]

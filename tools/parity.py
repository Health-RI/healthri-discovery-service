#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask two discovery services the same questions and report where their answers differ.

  tools/parity.py --java http://localhost:8090 --rust http://localhost:8091 --ckan http://localhost:5501 retrieve
  tools/parity.py ... search     (a set of search requests)
  tools/parity.py ... filters

Differences are grouped by JSON path (list positions folded to []), so a systematic difference shows once.
Use --show to print a few concrete examples per path. Exit status 1 when anything unexpected differs.

The search answers are not compared by position. The datasets are matched by identifier, and the differences that are
on purpose (README, "Comparing with the Java service") are counted apart as expected, not reported:
  - the free text: Java reads `~N` as a stray token, Rust as a typo, so the hits differ (so do the ranking and the
    phrase boost, which only change the order);
  - datasets without an identifier: Java never returns them, Rust does;
  - the filters of a search that finds nothing: Java returns none, Rust the filters;
  - the order of the datasets: Rust ranks by relevance.
The filter values that Rust merges by label (two "English") are in the `filters` run as `value` differences.
"""
import argparse
import collections
import json
import sys
import urllib.error
import urllib.request


def call(base, method, path, body=None, language=None):
    headers = {"Content-Type": "application/json"}
    if language:
        headers["Accept-Language"] = language
    data = json.dumps(body).encode() if body is not None else None
    request = urllib.request.Request(base + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.status, json.loads(response.read() or "null")
    except urllib.error.HTTPError as error:
        raw = error.read()
        try:
            return error.code, json.loads(raw)
        except ValueError:
            return error.code, raw.decode(errors="replace")


def walk(a, b, path, out):
    if isinstance(a, dict) and isinstance(b, dict):
        for key in sorted(set(a) | set(b)):
            if key not in a:
                out.append((path + "." + key, "only-rust", None, b[key]))
            elif key not in b:
                out.append((path + "." + key, "only-java", a[key], None))
            else:
                walk(a[key], b[key], path + "." + key, out)
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append((path + "[]", "length", len(a), len(b)))
        for x, y in zip(a, b):
            walk(x, y, path + "[]", out)
    elif a != b:
        out.append((path, "value", a, b))


def compare(label, java, rust, report):
    (js, jb), (rs, rb) = java, rust
    if js != rs:
        report[("status", label.split(" ")[0])].append((label, js, rs))
        return
    out = []
    walk(jb, rb, "", out)
    for path, kind, a, b in out:
        report[(kind, path)].append((label, a, b))


def dataset_key(dataset):
    return dataset.get("identifier") or dataset.get("id")


def compare_search(label, body, java, rust, report, expected):
    """Compare the answers to one search, leaving out what differs on purpose; those go to `expected` by reason."""
    (js, jb), (rs, rb) = java, rust
    if js != rs or not (isinstance(jb, dict) and isinstance(rb, dict)):
        return compare(label, java, rust, report)
    java_results = {dataset_key(d): d for d in jb.get("results") or []}
    rust_results = {dataset_key(d): d for d in rb.get("results") or []}
    free_text = bool((body.get("query") or "").strip())
    only_java = sorted(set(java_results) - set(rust_results))
    only_rust = sorted(set(rust_results) - set(java_results))
    same_hits = not only_java and not only_rust and jb.get("count") == rb.get("count")

    if not same_hits:
        if free_text:
            expected["free text: different hits (Java fuzzy bug)"].append(label)
        elif not only_java and all(not rust_results[k].get("identifier") for k in only_rust):
            expected["datasets without an identifier (Java hides them)"].append(label)
        elif (body.get("rows", 10) or 0) < max(jb.get("count") or 0, rb.get("count") or 0):
            expected["another page: the order is by relevance in Rust"].append(label)
        else:
            report[("count or hits", "")].append((label, jb.get("count"), rb.get("count")))
    elif [dataset_key(d) for d in jb.get("results") or []] != [dataset_key(d) for d in rb.get("results") or []]:
        expected["order of the datasets"].append(label)

    if jb.get("count") == 0 and rb.get("count") == 0 and jb.get("facets") != rb.get("facets"):
        expected["filters of a search with no hits"].append(label)
        jb, rb = dict(jb, facets=None), dict(rb, facets=None)
    out = []
    for key in sorted(set(java_results) & set(rust_results)):
        walk(java_results[key], rust_results[key], ".results[]", out)
    if same_hits:
        walk({k: v for k, v in jb.items() if k != "results"}, {k: v for k, v in rb.items() if k != "results"}, "", out)
    for path, kind, a, b in out:
        report[(kind, path)].append((label, a, b))


def ids(ckan, types):
    names = []
    for kind in types:
        start = 0
        while True:
            request = urllib.request.Request(
                ckan + "/api/3/action/package_search", data=json.dumps({"fq": "+type:" + kind, "rows": 100, "start": start, "fl": "name"}).encode(),
                headers={"Content-Type": "application/json"})
            result = json.load(urllib.request.urlopen(request, timeout=60))["result"]
            names += [r["name"] for r in result["results"]]
            start += 100
            if start >= result["count"]:
                break
    return names


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--java", required=True)
    p.add_argument("--rust", required=True)
    p.add_argument("--ckan", default="http://localhost:5501")
    p.add_argument("--show", type=int, default=2, help="examples to print per path")
    p.add_argument("--limit", type=int, default=0, help="only the first N datasets")
    p.add_argument("--language", default="en")
    p.add_argument("what", choices=["retrieve", "search", "filters"])
    args = p.parse_args()

    report = collections.defaultdict(list)
    expected = collections.defaultdict(list)
    count = 0
    if args.what == "retrieve":
        names = ids(args.ckan, ["dataset", "dataset_series"])
        if args.limit:
            names = names[: args.limit]
        for name in names:
            path = "/api/v1/datasets/" + name
            compare(name, call(args.java, "GET", path, language=args.language), call(args.rust, "GET", path, language=args.language), report)
            count += 1
    elif args.what == "filters":
        compare("filters", call(args.java, "GET", "/api/v1/filters", language=args.language), call(args.rust, "GET", "/api/v1/filters", language=args.language), report)
        count = 1
    else:
        from search_cases import CASES  # tools/search_cases.py
        for label, body in CASES:
            compare_search("search " + label, body, call(args.java, "POST", "/api/v1/datasets/search", body, args.language), call(args.rust, "POST", "/api/v1/datasets/search", body, args.language), report, expected)
            count += 1

    print("compared %d requests; %d differing paths" % (count, len(report)))
    if expected:
        print("\nexpected differences, not reported (on purpose):")
        for reason, labels in sorted(expected.items(), key=lambda item: -len(item[1])):
            print("  %3d  %s" % (len(labels), reason))
    for (kind, path), cases in sorted(report.items(), key=lambda item: -len(item[1])):
        print("\n[%s] %s  (%d)" % (kind, path, len(cases)))
        for label, a, b in cases[: args.show]:
            print("    %s\n        java: %s\n        rust: %s" % (label, json.dumps(a, ensure_ascii=False)[:160], json.dumps(b, ensure_ascii=False)[:160]))
    return 1 if report else 0


if __name__ == "__main__":
    sys.path.insert(0, __file__.rsplit("/", 1)[0])
    sys.exit(main())

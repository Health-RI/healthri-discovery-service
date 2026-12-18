#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Ask two discovery services the same questions and report where their answers differ.

  tools/parity.py --java http://localhost:8090 --rust http://localhost:8091 --ckan http://localhost:5501 retrieve
  tools/parity.py ... search     (a set of search requests)
  tools/parity.py ... filters

Differences are grouped by JSON path (list positions folded to []), so a systematic difference shows once.
Use --show to print a few concrete examples per path. Exit status 1 when anything differs.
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
            compare("search " + label, call(args.java, "POST", "/api/v1/datasets/search", body, args.language), call(args.rust, "POST", "/api/v1/datasets/search", body, args.language), report)
            count += 1

    print("compared %d requests; %d differing paths" % (count, len(report)))
    for (kind, path), cases in sorted(report.items(), key=lambda item: -len(item[1])):
        print("\n[%s] %s  (%d)" % (kind, path, len(cases)))
        for label, a, b in cases[: args.show]:
            print("    %s\n        java: %s\n        rust: %s" % (label, json.dumps(a, ensure_ascii=False)[:160], json.dumps(b, ensure_ascii=False)[:160]))
    return 1 if report else 0


if __name__ == "__main__":
    sys.path.insert(0, __file__.rsplit("/", 1)[0])
    sys.exit(main())

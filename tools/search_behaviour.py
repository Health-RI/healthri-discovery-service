#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Check the free-text search of a running discovery service against the Solr behind its CKAN.

  tools/search_behaviour.py --dds http://localhost:8080

The unit and API tests pin what is sent to CKAN. This asks the real CKAN and Solr, which is where the bug was: with
CKAN's default `dismax` parser the fuzzy suffix (`cancer~1`) is not an operator but a stray token `1`, which most
datasets contain, so nonsense found most of the catalogue. It needs a catalogue with at least one dataset that has a
title word of six letters or more. Exit status 1 when a check fails.
"""
import argparse
import json
import re
import sys
import urllib.error
import urllib.request


def search(base, body):
    request = urllib.request.Request(
        base + "/api/v1/datasets/search",
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.status, json.loads(response.read())
    except urllib.error.HTTPError as error:
        return error.code, None


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dds", required=True, help="base URL of the discovery service")
    base = parser.parse_args().dds.rstrip("/")

    failures = []

    def check(label, ok, detail=""):
        print(("ok    " if ok else "FAIL  ") + label + (f"  ({detail})" if detail else ""))
        if not ok:
            failures.append(label)

    status, everything = search(base, {"query": ""})
    if status != 200 or not everything["count"]:
        sys.exit(f"the catalogue is empty or the service does not answer (HTTP {status})")
    total = everything["count"]

    words = [w for r in everything["results"] for w in re.findall(r"[A-Za-z]{6,}", r.get("title") or "")]
    if not words:
        sys.exit("no title word of six letters or more in the first page: cannot build a typo")
    word = words[0].lower()
    typo = word[:2] + word[3:]  # one letter missing

    _, exact = search(base, {"query": word})
    _, misspelled = search(base, {"query": typo})
    check(f"the word '{word}' finds datasets", exact["count"] > 0, f"{exact['count']} of {total}")
    check(f"the typo '{typo}' finds them too", misspelled["count"] >= exact["count"] > 0, f"{misspelled['count']} hits")

    for nonsense in ["xyzzyq", "zzzzqqqq", "qwxzvk plmokn"]:
        _, answer = search(base, {"query": nonsense})
        check(f"nonsense '{nonsense}' finds nothing", answer["count"] == 0, f"{answer['count']} of {total}")

    # The old stray tokens were the digits 1 and 2: a number next to nonsense must not match through them either.
    _, answer = search(base, {"query": "zzzzqqqq 1"})
    check("nonsense next to a digit finds nothing", answer["count"] == 0, f"{answer['count']} of {total}")

    awkward_inputs = ["AND", "OR", "NOT", "NOT " + word, word + " AND", "(", ")", "-", "+", '"', f'"{word}',
                      f'"{word}"', "a:b", "*", "?", "\\", "~", "~2", "title:" + word, "!!", "{!dismax}", "&&", "||"]
    for awkward in awkward_inputs:
        status, _ = search(base, {"query": awkward})
        check(f"awkward input {awkward!r} is answered", status == 200, f"HTTP {status}")

    print()
    if failures:
        print(f"{len(failures)} check(s) failed")
        sys.exit(1)
    print("all checks passed")


if __name__ == "__main__":
    main()

#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Stichting Health-RI
#
# SPDX-License-Identifier: Apache-2.0

# Print the next release version (X.Y.Z, without the v) for a bump of patch, minor or major.
#
# The latest release is the highest vX.Y.Z tag. Other tags (the upstream/* tags of the forks) are ignored.
# Without a release tag the first release is 1.0.0, whatever the bump.
#
# Run from a clone that has the tags (fetch-depth: 0 in actions/checkout).
set -euo pipefail

bump="${1:-}"
case "$bump" in
  patch | minor | major) ;;
  *)
    echo "usage: $0 patch|minor|major" >&2
    exit 2
    ;;
esac

latest=$(git tag --list 'v*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -n 1 || true)
if [ -z "$latest" ]; then
  echo "1.0.0"
  exit 0
fi

IFS=. read -r major minor patch <<<"${latest#v}"
case "$bump" in
  major) echo "$((major + 1)).0.0" ;;
  minor) echo "${major}.$((minor + 1)).0" ;;
  patch) echo "${major}.${minor}.$((patch + 1))" ;;
esac

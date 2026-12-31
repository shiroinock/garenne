#!/bin/sh
# Read git diff --name-only --no-renames, one path per line. Git quotes
# unusual names (including embedded newlines), so they fail the suffix check.
scope=all
while IFS= read -r path || [ -n "$path" ]; do
  case "$path" in
    # Generated setup guides and bundled skills are checked by Rust tests.
    docs/setup/*|mods/skills/*) scope=all; break ;;
    *.md) scope=docs ;;
    *) scope=all; break ;;
  esac
done
echo "$scope"

#!/bin/sh
# Read git diff --name-only --no-renames, one path per line. Git quotes
# unusual names (including embedded newlines), so they fail the suffix check.
scope=all
while IFS= read -r path || [ -n "$path" ]; do
  case "$path" in
    # Keep build and test inputs in flake.nix covered, even for new Markdown files.
    crates/*|schema/*|licenses/*|scripts/*|spec/*|mods/*|app/*|ios/*|.github/*|.garenne/*|docs/setup/*) scope=all; break ;;
    *.md) scope=docs ;;
    *) scope=all; break ;;
  esac
done
echo "$scope"

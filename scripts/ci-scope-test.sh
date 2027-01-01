#!/bin/sh
set -eu
cd "$(dirname "$0")"
check() {
  expected=$1
  shift
  actual=$(for path do printf '%s\n' "$path"; done | sh ci-scope.sh)
  if [ "$actual" != "$expected" ]; then
    echo "expected $expected, got $actual for [$*]" >&2
    exit 1
  fi
}
check docs README.md 'docs/使い方 1.md'
check all README.md src/lib.rs
check all src/lib.rs README.md
check all
check all README.md ''
check all README.MD
check all docs/setup/far.md
check all README.md mods/skills/ask-permission/SKILL.md
check all '"a.rs\nb.md"'
check docs AGENTS.md CLAUDE.md docs/verify/unit-sort.md docs/setup-notes.md
for dir in crates schema licenses scripts spec mods app ios .github .garenne docs/setup; do
  check all README.md "$dir/nested/input.md"
done
check all spec/README.md

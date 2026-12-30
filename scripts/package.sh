#!/bin/sh
# Run from the repository root. Pass an output path and optionally a release ref.
set -eu
archive=${1:?Usage: scripts/package.sh output.zip [ref]}
if [ -e "$archive" ] || [ -L "$archive" ]; then
  echo "Refusing to overwrite $archive" >&2
  exit 1
fi
ref=${2:-HEAD}
set -- .claude-plugin 'scripts/*.mjs' skills LICENSE 'README*.md'
# The v1 package also shipped a Magpie migration file.
legacy=integrations/magpie-antigravity.json
if git cat-file -e "$ref:$legacy" 2>/dev/null; then
  set -- "$@" "$legacy"
fi
git archive --format=zip --output="$archive" "$ref" -- "$@"

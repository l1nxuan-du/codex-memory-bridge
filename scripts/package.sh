#!/bin/sh
# Run from the repository root. Pass an output path and optionally a release ref.
set -eu
archive=${1:?Usage: scripts/package.sh output.zip [ref]}
if [ -e "$archive" ] || [ -L "$archive" ]; then
  echo "Refusing to overwrite $archive" >&2
  exit 1
fi
git archive --format=zip --output="$archive" "${2:-HEAD}" -- \
  .claude-plugin scripts/session-start.mjs skills integrations LICENSE 'README*.md'

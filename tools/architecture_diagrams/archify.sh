#!/usr/bin/env bash
# Run from Heft's root with Node 24. Only the pinned adapter runs during setup.
set -euo pipefail
revision=35d69a32ced566d33a665c734030ca8672c580a7
adapter=target/projections-archify
renderers=.github/projections/renderers/archify

build() (
  mkdir -p target "$renderers"
  local staging
  staging=$(mktemp -d target/archify.XXXXXXXX)
  trap 'rm -rf "$staging"' EXIT
  curl -fsSL "https://codeload.github.com/nirendy/projections-archify/tar.gz/$revision" | tar xz -C "$staging" --strip-components=1
  (cd "$staging" && npm ci && npm run setup && npm run build)
  rm -rf "$adapter" "$renderers/graph" "$renderers/sequence"
  mv "$staging" "$adapter"
  cp -R "$adapter/dist/graph" "$adapter/dist/sequence" "$renderers/"
)

export_view() (
  local file
  file=$(mktemp -d)
  trap 'rm -rf "$file"' EXIT
  "${PROJECTIONS:-projections}" show -p "$1" --trust --output "$file/view.json"
  "${PROJECTIONS:-projections}" show --from "$file/view.json" --trust --projections .github/projections --html "$2"
)

case "${1:-}" in
  build) build ;;
  export) export_view "${2:?projection id required}" "${3:?output HTML required}" ;;
  *) echo 'Usage: tools/architecture_diagrams/archify.sh build | export PROJECTION OUTPUT.html' >&2; exit 2 ;;
esac

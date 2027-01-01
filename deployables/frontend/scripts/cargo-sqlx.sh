#!/bin/sh
# runs cargo with a throwaway sqlite db built from the migrations, so the sqlx
# macros check every query against the current schema and there is no cache to refresh.
# `tauri ...` runs the tauri cli instead of cargo, with the same db
set -eu
cd "$(dirname "$0")/../src-tauri"
py=python3
"$py" -c "" >/dev/null 2>&1 || py=python # on windows python3 is only a store stub
fixture_url="$("$py" ../scripts/prepare-test-db.py)"
trap 'rm -f "${fixture_url#sqlite:}"' EXIT
export DATABASE_URL="$fixture_url"
if [ "${1:-}" = tauri ]; then
  cd .. && pnpm "$@"
else
  cargo "$@"
fi

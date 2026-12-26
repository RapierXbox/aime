#!/bin/sh
set -eu
exec sh "$(dirname "$0")/cargo-sqlx.sh" test --lib "$@"

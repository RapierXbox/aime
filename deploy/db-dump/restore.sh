#!/usr/bin/env bash
# puts a dump of the database back. on the server: sudo deploy/db-dump/restore.sh /var/backups/aime/aime-<day>.dump
# what is in the database now stays next to it under another name, that is printed at the end
set -euo pipefail
dump=${1:?which dump?}
[[ -r $dump ]] || { echo "cannot read $dump"; exit 1; }
project=${PROJECT:-aime}
old=before_restore_$(date -u +%Y%m%d_%H%M%S)

# the variables are the ones of the container
# shellcheck disable=SC2016
db() { docker exec -i "$project-db-1" bash -euc 'export PGUSER=$POSTGRES_USER; '"$1"; }

# into a new database first, so a broken dump changes nothing
db 'dropdb --if-exists restoring; createdb restoring; pg_restore --exit-on-error --no-owner -d restoring' < "$dump"

docker stop "$project-backend-1" > /dev/null
trap 'docker start "$project-backend-1" > /dev/null' EXIT
# shellcheck disable=SC2016
db 'psql -qX1 -v ON_ERROR_STOP=1 -v now="$POSTGRES_DB" -v old='"$old"' -d postgres -f -' << 'EOF'
ALTER DATABASE :"now" RENAME TO :"old";
ALTER DATABASE restoring RENAME TO :"now";
EOF
echo "restored $dump, the database from before is called $old now. when nobody needs it anymore:"
echo "docker exec $project-db-1 sh -c 'dropdb -U \"\$POSTGRES_USER\" $old'"

#!/usr/bin/env bash
# puts a dump of the database back. on the server: sudo deploy/db-dump/restore.sh /var/backups/aime/aime-<day>.dump
# what is in the database now stays next to it under another name, that is printed at the end.
# with that name instead of a dump it goes back to it
set -euo pipefail
from=${1:?which dump?}
project=${PROJECT:-aime}
old=before_restore_$(date -u +%Y%m%d_%H%M%S)

# the variables are the ones of the container
# shellcheck disable=SC2016
db() { docker exec -i "$project-db-1" bash -euc 'export PGUSER=$POSTGRES_USER; '"$1"; }

if [[ ! $from =~ ^before_restore_[0-9_]+$ ]]; then
  [[ -f $from && -r $from ]] || { echo "cannot read $from"; exit 1; }
  # into a new database first, so a broken dump changes nothing
  db 'dropdb --if-exists restoring; createdb restoring; pg_restore --exit-on-error --no-owner -d restoring' < "$from"
  from=restoring
fi

docker stop "$project-backend-1" > /dev/null
trap 'docker start "$project-backend-1" > /dev/null' EXIT
# a running dump or a forgotten psql would keep the database from being renamed
# shellcheck disable=SC2016
db 'psql -qX1 -o /dev/null -v ON_ERROR_STOP=1 -v now="$POSTGRES_DB" -v from='"$from"' -v old='"$old"' -d postgres -f -' << 'EOF' || { echo "nothing changed"; exit 1; }
SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity WHERE datname IN (:'now', :'from');
ALTER DATABASE :"now" RENAME TO :"old";
ALTER DATABASE :"from" RENAME TO :"now";
EOF
echo "restored $1, the database from before is called $old now. to go back to it:"
echo "sudo $0 $old"
echo "when nobody needs it anymore:"
echo "docker exec $project-db-1 sh -c 'dropdb -U \"\$POSTGRES_USER\" $old'"

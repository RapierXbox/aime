#!/usr/bin/env bash
# dumps the database once a day (utc) into /dumps, right away if there is none of today.
# runs in the db-dump container of the compose file, restore.sh puts one back
set -euo pipefail
umask 077
cd /dumps

while true; do
  dump=aime-$(date -u +%F).dump
  if [[ ! -e $dump ]]; then
    # left over when the container was killed in the middle of one
    rm -f ./aime-*.dump.part
    # old ones only go when there is a new one
    if pg_dump --format custom --file "$dump.part" && mv "$dump.part" "$dump"; then
      echo "dumped the database to $dump"
      find . -maxdepth 1 -name 'aime-*.dump' -mtime "+$KEEP_DAYS" -print -delete
    else
      echo "the dump failed, next try in 10 minutes"
      rm -f "$dump.part"
    fi
  fi
  sleep 600
done

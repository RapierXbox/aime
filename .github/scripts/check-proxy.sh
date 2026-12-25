#!/usr/bin/env bash
# checks whose address the backend counts logins for when there is another proxy in front of caddy:
# real caddy and backend, clients that lie about their address, over ipv4 and ipv6. and that no proxy
# holds a chat answer back.
# needs ansible, and the images aime-backend and aime-caddy of a stack that is built already.
# usage: check-proxy.sh [options for ansible, like -e @ci.yml]
set -euo pipefail
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
export CADDYFILE=$tmp/Caddyfile MODELS_DIR=$tmp # the stub needs no models

compose() {
  docker compose -p "${PROJECT:-aime-proxy-check}" --profile edge \
    -f deploy/compose/docker-compose.yml -f .github/scripts/proxy/compose.yml "$@"
}
cleanup() {
  local status=$?
  ((status == 0)) || compose logs --tail 30 backend caddy proxy || true
  compose down -v --timeout 1 > /dev/null 2>&1 || true
  rm -rf "$tmp"
  exit "$status"
}
trap cleanup EXIT

# start <trusted proxies as json> [options for ansible]: a new stack, so nobody has used up anything yet
start() {
  local trusted=$1
  shift
  (cd ansible && ansible aime-int "$@" -m ansible.builtin.template \
    -a "src=roles/aime/templates/opt/aime/deploy/caddy/Caddyfile.j2 dest=$CADDYFILE mode=0644" \
    -e "{\"aime_host\": {\"trusted_proxies\": $trusted}}") > "$tmp/log" 2>&1 || { cat "$tmp/log"; exit 1; }
  compose down -v --timeout 1 > /dev/null 2>&1
  compose up -d --wait db backend model caddy proxy alice bob > "$tmp/log" 2>&1 || { cat "$tmp/log"; exit 1; }
  compose exec -T alice curl -fsS -o /dev/null --retry 20 --retry-delay 1 --retry-all-errors http://proxy-outside/healthz
}

# check <what> <at least> <at most> <who> <proxy, broken or caddy> <address in the forged header> <logins>
# counts the logins in a row that get through to the backend (400, there is no email in them), the others
# are one too many (429). 10 at once are allowed, then one more every 3 seconds. %i is another number each time
check() {
  local statuses passed
  # shellcheck disable=SC2016 # for the shell in the container
  statuses=$(compose exec -T "$4" sh -c '
    for i in $(seq "$4"); do
      curl -s -o /dev/null -w "%{http_code}\n" "-$1" -H "X-Forwarded-For: $(echo "$3" | sed "s/%i/$i/")" \
        -d "{}" "http://$2-outside/v1/auth/password"
    done' sh "$ip" "$5" "$6" "$7")
  passed=$(grep -c 400 <<< "$statuses" || true)
  if (($(grep -cE '^(400|429)$' <<< "$statuses") != $7 || passed < $2 || passed > $3)); then
    echo "FAIL ipv$ip $1: $passed of $7 got through, want $2 to $3. $(sort <<< "$statuses" | uniq -c | xargs)"
    exit 1
  fi
  echo "ok   ipv$ip $1: $passed of $7 got through"
}

echo "caddy trusts the proxy"
start '["198.51.100.10", "2001:db8:2::10"]' "$@"
for ip in 4 6; do
  if ((ip == 4)); then bob=192.0.2.11 fake=203.0.113.%i; else bob=2001:db8:1:b::11 fake=2001:db8:f:%i::1; fi
  check "alice, a made up address each time" 10 13 alice proxy "$fake" 20
  check "alice as bob" 0 5 alice proxy "$bob" 10
  check "alice past the proxy" 0 5 alice caddy "$fake" 10
  check "alice past the proxy as bob" 0 5 alice caddy "$bob" 10
  check "bob has all of his left" 10 10 bob proxy "" 10
  check "bob past the proxy" 0 5 bob caddy "$fake" 10
done
for ip in 4 6; do
  if ((ip == 4)); then fake=203.0.113.%i; else fake=2001:db8:f:%i::1; fi
  # counts as the proxy, which has an ipv4 and an ipv6 address
  check "alice, a made up address each time and a proxy caddy cannot read" 0 25 alice broken "$fake" 30
done

# the page for passkeys is for the browser, with rules of its own. the link to it has the https address
page=$(compose exec -T alice curl -fsSi http://proxy-outside/v1/passkey)
for want in '^content-security-policy: default-src .none.' '^cache-control: no-store' 'src="/v1/passkey/page.js"'; do
  grep -qi "$want" <<< "$page" || { echo "FAIL passkey page without $want"; exit 1; }
done
# shellcheck disable=SC2016 # for the shell in the container
compose exec -T alice sh -c '
  challenge=$(head -c 32 /dev/urandom | base64 | tr +/ -_ | tr -d =)
  curl -fsS -d "{\"code_challenge\": \"$challenge\", \"redirect_port\": 50000, \"state\": \"0123456789abcdef\"}" \
    http://proxy-outside/v1/auth/passkey/begin' | grep -q '"https://aime.example.com/v1/passkey#' \
  || { echo "FAIL passkey link"; exit 1; }
echo "ok   passkey page and link"

# the fake model waits 4 seconds between its two words. a login needs a signature, so the session goes in by hand
compose exec -T db psql -q -U aime aime << 'EOF'
WITH a AS (INSERT INTO accounts (email) VALUES ('chat@example.com') RETURNING id),
  d AS (INSERT INTO devices (account_id, name, public_key) SELECT id, 'curl', '' FROM a RETURNING id, account_id)
INSERT INTO sessions (account_id, device_id, token_hash, expires_at)
SELECT account_id, id, sha256('chat-token'), now() + interval '1 hour' FROM d;
EOF
# shellcheck disable=SC2016 # for the shell in the container
answer=$(compose exec -T alice sh -c '
  curl -fsSN --compressed -H "Authorization: Bearer chat-token" http://proxy-outside/v1/chat \
    -d "{\"model\": \"standard\", \"stream\": true, \"messages\": [{\"role\": \"user\", \"content\": \"hi\"}]}" |
    while read -r line; do echo "$(date +%s) $line"; done')
seconds=$(awk '/"one"/ {one = $1} /"two"/ {two = $1} /event: done/ {done = 1} END {print done ? two - one : -1}' <<< "$answer")
((seconds >= 2)) || { echo "FAIL chat answer was held back: $answer"; exit 1; }
echo "ok   chat answer comes while it is written, ${seconds}s between two words"

echo "caddy does not know the proxy"
start '[]' "$@"
for ip in 4 6; do
  if ((ip == 4)); then fake=203.0.113.%i; else fake=2001:db8:f:%i::1; fi
  check "alice without a proxy, a made up address each time" 10 13 alice caddy "$fake" 20
  check "bob without a proxy" 10 10 bob caddy "" 10
done
ip=4
check "everybody behind the proxy together" 10 25 alice proxy "$fake" 30 # it has an ipv4 and an ipv6 address
check "bob behind the proxy" 0 5 bob proxy "" 10

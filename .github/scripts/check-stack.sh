#!/usr/bin/env bash
# checks a running stack from the outside, over the ip it is published on.
# usage: GRAFANA_USER=... GRAFANA_PASSWORD=... check-stack.sh <ip>
set -euo pipefail
ip=$1

get() { curl -fsS --max-time 10 --retry 20 --retry-delay 3 --retry-all-errors "$@"; }
fail() { echo "FAIL $1"; exit 1; }

get "http://$ip/healthz" > /dev/null
get "http://$ip/readyz" > /dev/null
echo "ok   api: healthz and readyz"

index=$(get "http://$ip/")
[[ $index == *'id="root"'* ]] || fail "/ is not the spa"
[[ $(get "http://$ip/some/client/route") == "$index" ]] || fail "unknown paths do not fall back to the spa"
asset=$(grep -oE '/assets/[^"]+\.js' <<< "$index" | head -n 1)
headers=$(get -D - -o /dev/null "http://$ip$asset")
grep -qi 'cache-control:.*immutable' <<< "$headers" || fail "$asset is not cached"
[[ $(get "http://$ip/metrics") == "$index" ]] || fail "/metrics is reachable from outside"
echo "ok   spa: index, client routes, assets"

# the first scrape is up to 15s after the start
for _ in {1..20}; do
  targets=$(docker exec aime-prometheus-1 wget -qO- 'http://localhost:9090/api/v1/targets?state=active' |
    jq -r '.data.activeTargets[] | "\(.labels.job)=\(.health)"' | sort | paste -sd ' ')
  [[ $targets == "aime-backend=up prometheus=up" ]] && break
  sleep 3
done
[[ $targets == "aime-backend=up prometheus=up" ]] || fail "prometheus targets: $targets"
echo "ok   prometheus: $targets"
rules=$(docker exec aime-prometheus-1 wget -qO- http://localhost:9090/api/v1/rules)
[[ $(jq '[.data.groups[].rules[] | select(.health != "err")] | length' <<< "$rules") -ge 5 ]] || fail "prometheus rules: $rules"
echo "ok   prometheus: alert rules"

grafana() { get -u "$GRAFANA_USER:$GRAFANA_PASSWORD" "http://$ip:3000$1"; }
uid=$(grafana /api/datasources/name/Prometheus | jq -r .uid)
[[ $(grafana "/api/datasources/uid/$uid/health" | jq -r .status) == OK ]] || fail "grafana cannot query prometheus"
[[ $(curl -s -o /dev/null -w '%{http_code}' -u admin:admin "http://$ip:3000/api/org") == 401 ]] || fail "grafana takes admin:admin"
echo "ok   grafana: login and datasource"

# no grep -q behind a pipe: it stops reading at the first hit, and with pipefail that fails at random
logs=$(docker logs aime-backend-1 2>&1)
grep -q '"msg":"listening".*"backend":"onnx"' <<< "$logs" || fail "the backend does not run onnx"
echo "ok   backend: onnx"

#!/usr/bin/env bash
# brings up the tunnel from $WG_CONFIG and checks that host:port behind it answers.
# usage: WG_CONFIG=... wireguard-up.sh <host> <port>
#
# the action logs are public, so this only says what is wrong and never prints the
# config or the output of wg (its errors quote config lines)
set -euo pipefail

host=$1
port=$2

fail() {
  echo "::error title=$1::$2"
  exit 1
}

config=$(tr -d '\r' <<<"${WG_CONFIG:-}")
[[ -n ${config//[[:space:]]/} ]] || fail "WG_CONFIG is empty" "Set the secret WG_CONFIG to a complete wg-quick config."

# wg-quick is fine with a config that has none of these. it then brings up an interface
# without address and routes, and everything after it just times out
missing=
for line in '\[Interface\]' 'PrivateKey *=' 'Address *=' '\[Peer\]' 'PublicKey *=' 'Endpoint *=' 'AllowedIPs *='; do
  grep -qiE "^[[:space:]]*$line" <<<"$config" || missing+=" $(tr -d '\\ *=' <<<"$line")"
done
[[ -z $missing ]] || fail "WG_CONFIG is incomplete" \
  "Not found at the start of a line:$missing. The secret has $(wc -l <<<"$config") line(s), it must be the whole wg-quick config with its line breaks."

sudo install -D -m 600 /dev/stdin /etc/wireguard/wg0.conf <<<"$config"
sudo wg-quick up wg0 >/dev/null 2>&1 || fail "wg-quick up failed" "WG_CONFIG has all sections but wg-quick rejects it. Try the same config on another machine to see the error."

[[ "$(ip -o route get "$host")" == *" dev wg0 "* ]] || fail "No route to $host" "AllowedIPs in WG_CONFIG does not cover $host."

echo "waiting for $host:$port behind the tunnel"
for _ in {1..10}; do
  if timeout 5 bash -c "</dev/tcp/$host/$port" 2>/dev/null; then
    echo "$host:$port answers"
    exit 0
  fi
  sleep 2
done

handshake=$(sudo wg show wg0 latest-handshakes | awk '$2 > max { max = $2 } END { print max + 0 }')
if [[ $handshake == 0 ]]; then
  fail "No wireguard handshake" "The hub never answered. It is down, Endpoint or PublicKey in WG_CONFIG is wrong, or the hub does not know the key of this peer."
fi
if ping -c 2 -W 3 "$host" >/dev/null 2>&1; then
  fail "$host:$port is closed" "The tunnel works and $host answers ping, but nothing accepts connections on port $port. Check sshd and the firewall on the server."
fi
fail "$host is unreachable" "The tunnel to the hub works but $host does not answer. The server is off, its own tunnel is down, or the hub does not forward to it."

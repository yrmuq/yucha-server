#!/usr/bin/env bash
set -euo pipefail

image=$1
version=$(docker image inspect --format '{{ index .Config.Labels "org.opencontainers.image.version" }}' "$image")
display=$(docker run --network=none --rm "$image" --version)
if [[ "$version" = *-dev.* ]]; then
    test "$display" = "Yucha Server dev $version"
elif [[ "$version" =~ ^v[0-9] ]]; then
    test "$display" = "Yucha Server ${version#v}"
fi
test "$(docker image inspect --format '{{ .Config.User }}' "$image")" = "10001:10001"
id=$(docker run -d --read-only --cap-drop=ALL --security-opt=no-new-privileges \
    -p 127.0.0.1::8999 "$image" --ipv4-only --password 'local test only' --salt 'private integration fixture')
trap 'docker rm -f "$id" >/dev/null' EXIT
port=$(docker port "$id" 8999/tcp | cut -d: -f2)
python3 tests/protocol.py "$port" Compatibility.test_two_clients
docker stop "$id" >/dev/null
test "$(docker inspect --format '{{ .State.ExitCode }}' "$id")" = 0

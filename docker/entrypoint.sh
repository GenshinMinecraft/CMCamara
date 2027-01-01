#!/bin/sh
set -eu

# Config path inside the container; override with CMCAMARA_CONFIG.
CONFIG="${CMCAMARA_CONFIG:-/config/config.toml}"

if [ "$#" -eq 0 ]; then
    set -- serve
fi

# First `serve` with an empty /config volume: generate a config with random
# credentials and switch the listeners from loopback to 0.0.0.0 so they are
# reachable through -p mappings. The generated password/tokens are printed to
# the container log once by `init-config`; save them.
if [ ! -f "$CONFIG" ] && [ "$1" = "serve" ]; then
    mkdir -p "$(dirname "$CONFIG")"
    cmcamara --config "$CONFIG" init-config
    sed -i 's|^bind = "127\.0\.0\.1:9092"|bind = "0.0.0.0:9092"|' "$CONFIG"
    sed -i 's|^allow_remote = false|allow_remote = true|' "$CONFIG"
    sed -i 's|^bind = "127\.0\.0\.1"|bind = "0.0.0.0"|' "$CONFIG"
fi

exec cmcamara --config "$CONFIG" "$@"

#!/bin/sh
set -eu
export SCCACHE_CACHE_SIZE=1G
phase=$1
shift
mkdir -p /build-metrics
export RUSTC_WRAPPER=/usr/local/bin/sccache
export SCCACHE_DIR=/var/cache/prokrust-sccache
export SCCACHE_GHA_ENABLED=false
sccache --start-server
sccache --zero-stats
trap 'sccache --stop-server >/dev/null 2>&1 || true' EXIT HUP INT TERM
/usr/bin/time -v -o "/build-metrics/$phase-resources.txt" "$@"
sccache --show-stats
sccache --show-stats --stats-format=json > "/build-metrics/$phase-sccache.json"

if [ -d target/cargo-timings ]; then
  mkdir -p "/build-metrics/$phase-timings"
  cp target/cargo-timings/*.html "/build-metrics/$phase-timings/"
fi

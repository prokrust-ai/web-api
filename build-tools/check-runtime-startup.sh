#!/bin/sh
set -eu

binary=$1
output=$(mktemp)
trap 'rm -f "$output"' EXIT HUP INT TERM
status=0
PROKRUST_WORKLOAD_PLACEMENT_PROFILE=build-smoke-invalid timeout 15 "$binary" >"$output" 2>&1 || status=$?
# The real entrypoint emits its banner and rejects this input before network use.

test "$status" -eq 1
jq -es --arg reason 'workload placement profile must be standard or arm64' '
  length == 2 and all(.[]; .component == "prokrust-web-api") and
  .[0].level == "info" and .[0].message == "starting" and (.[0].version | length > 0) and
  .[1].level == "error" and (.[1].message | contains($reason))
' "$output" >/dev/null

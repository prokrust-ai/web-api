#!/bin/sh
set -eu

case "$1" in
  amd64)
    tool_arch=x86_64
    sccache_sha=45f1447fbe231e3037bde351ef70677dd212216c8d62ae7ca409fecc4d6acc89
    ;;
  arm64)
    tool_arch=aarch64
    sccache_sha=2b3284d5da3b46a47dc4229e75bb7b88ac4aa99c8d754fb7d2f84997e5a4354a
    ;;
  *) echo "unsupported build architecture: $1" >&2; exit 1 ;;
esac

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
curl -fsSL --retry 5 "https://github.com/mozilla/sccache/releases/download/v0.18.0/sccache-v0.18.0-$tool_arch-unknown-linux-musl.tar.gz" -o "$tmp/sccache.tar.gz"
printf '%s  %s\n' "$sccache_sha" "$tmp/sccache.tar.gz" | sha256sum -c -
mkdir "$tmp/sccache"
tar xf "$tmp/sccache.tar.gz" --strip-components=1 -C "$tmp/sccache"
install -m 0755 "$tmp/sccache/sccache" /usr/local/bin/sccache
sccache --version

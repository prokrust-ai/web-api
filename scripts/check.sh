#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
python3 scripts/check-sdk.py
python3 scripts/export-http-api.py --check
python3 -m unittest discover -s tests
helm lint charts/web-api --strict
helm template prokrust charts/web-api --namespace prokrust-test > /dev/null
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cd ui
pnpm install --frozen-lockfile
pnpm run format:check
pnpm test
pnpm build
if [ "${1:-}" = "--browser" ]; then
    pnpm exec playwright install --only-shell chromium
    CI=1 pnpm run test:browser --workers=2
fi

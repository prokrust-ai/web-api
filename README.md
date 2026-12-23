# Prokrust Web API and UI

The Rust API serves the Vue application at `/ui/` and handles Connect RPCs on
the same origin. Together they provide a browser interface for workspaces,
connections, data, training, predictions and licensing status. One image
contains the API binary and the production browser assets.

## Run the checks

Use Rust 1.97.1 with rustfmt and Clippy, Python 3.11 or later, Helm 3,
Node.js 24 and pnpm 12.18.0. The checked-in toolchain file selects Rust.
Install the pinned package manager with `npm install --global pnpm@12.18.0`.

```sh
./scripts/check.sh
```

Add `--browser` to install the Chromium headless shell and run Playwright.
On Linux, install the Chromium system dependencies first. Browser tests
use local HTTP fixtures. The default Rust tests run without a cluster,
Redis or cloud credentials. Optional integration tests report their
prerequisites when skipped. Use only disposable environments for them.

## Run locally

```sh
pnpm --dir ui install --frozen-lockfile
pnpm --dir ui build
PROKRUST_UI_DIR="$PWD/ui/dist" PROKRUST_WEB_API_BIND=127.0.0.1:8080 \
  cargo run --locked -p prokrust-web-api
```

The API loads Kubernetes configuration at startup. Select the intended
cluster before starting the server. Actual workspace access requires the
Prokrust resources and caller permissions in that cluster. Serve browser
sessions over HTTPS with the configured origin. See [authentication and
RBAC](docs/oidc-access.md). For UI development, [run Vite](ui/README.md#run-locally)
with the API as its proxy target.

## Try a private prediction

Enable the [inference playground](charts/web-api/README.md#private-inference-playground)
in System and the participating workspace. The caller needs `get` and
`predict` on the named `InferenceEndpoint` for both operations. The browser
uses Web API on the same origin. The predictor can stay private.

In **Predictions**, open a ready online endpoint and expand **Playground**.
Enter an existing graph entity ID and, for a temporal model, a UTC time
within snapshot coverage. Choose **Run prediction** for a baseline. To
compare events, choose an allowed table and enter a JSON object or an
array of rows. Use **Add row** to append another template when the table
allows multiple events. **Compare predictions** scores the snapshot alone
and then with all entered rows at the same cutoff. Neither call modifies
the graph or creates a batch prediction run.

The [HTTP contract](contracts/http/openapi.json) documents two optional
JSON POST operations. Set `WEB_ORIGIN` to the Web API HTTPS origin,
`WORKSPACE` to the namespace, `ENDPOINT` to the Kubernetes resource name
and `KUBE_TOKEN` to the caller's bearer token. Use `kubectl` and `jq`
to pin a ready revision and inspect the accepted inputs.

```sh
service="$WEB_ORIGIN/prokrust.api.v1alpha1.PlaygroundService"
target=$(kubectl -n "$WORKSPACE" get inferenceendpoints.ml.prokrust.ai "$ENDPOINT" -o json |
  jq -ce 'select(.status.phase == "Ready" and
    .status.availableRevisionDigest == .status.desiredRevisionDigest) |
    {namespace: .metadata.namespace, name: .metadata.name, uid: .metadata.uid,
     revisionDigest: .status.availableRevisionDigest}')
curl --fail-with-body -H "Authorization: Bearer $KUBE_TOKEN" \
  -H 'Content-Type: application/json' --data-binary "$target" "$service/Describe"
```

Replace the sample entity and observation time below. Send `entityId` as
text even for integer keys. Supply `timestampNs` as decimal Unix nanoseconds
only if `Describe` returned `temporal: true`.

```sh
printf '%s' "$target" |
  jq -c '. + {entityId: "42", timestampNs: "1735689600000000000"}' |
  curl --fail-with-body -H "Authorization: Bearer $KUBE_TOKEN" \
    -H 'Content-Type: application/json' --data-binary @- "$service/Predict"
```

The result contains `baseline`. To also return `withEvent`, add a
`context` string encoding an object of allowed table aliases to arrays of
rows. For example, include `context: ({events: [{id: "9007199254740993",
node_id: "42", target_id: "123", created_at: "1735689600000000000"}]} | tojson)`
in the `jq` object for a matching schema. Respect `maxRows` and `maxBytes`.
Column hints require read access to the pinned definitions and snapshots.
If the endpoint changes, refresh its identity before trying again.

## Delete a prediction query

Deploy the matching Operator and its query admission webhook before enabling
query deletion. In the query's **Delete** dialog, review the exact resource
names, active runs and blockers. Ordinary deletion requires an empty query.
To cancel active runs and remove all listed records, select **Also delete all
dependent resources** and type the query name. This keeps shared snapshots,
source data and external artifact bytes.

For Connect clients, call `ReviewDeletion` with the query UID. Only submit a
cascade when `queryCascade.allowed` is true. Copy the reviewed resource
version and the entire `queryCascade.children` list into the query deletion
request. Supply a unique `queryCascade.requestId` of 8 to 64 characters and
reuse it if the request is interrupted. Never infer deletion targets from a
name or label. Models follow their training query. Predictions follow the
explicit scoring query when supplied and otherwise the model's training query.

The caller must be able to read the workspace inventory, patch and delete
the query, and delete every target. Resolve external consumers such as serving
endpoints first. The Operator rechecks the inventory, waits for run cleanup
and removes the query last. Inspect `ml.prokrust.ai/query-cascade-progress`
on the query for progress or blockers. An accepted request can continue
after the browser closes.

## Build the container

```sh
docker build --target web-api --build-arg PROKRUST_BUILD_VERSION=1.0.0-dev \
  -t web-api:dev .
```

The build fetches public packages and bundles the UI with the statically
linked API. It checks the executable before packaging the non-root image.
The Dockerfile also provides `debug-symbols`, `build-metrics` and
`build-output` targets. The [Web API chart](charts/web-api/README.md)
is embedded in Prokrust System. A development image carries no official
release signature.

## Releases

To cut a release candidate, merge `main` into `pre-release` through a pull
request using a merge commit. For a stable release, merge `main` into
`release` the same way. [Promotion](.github/workflows/promote.yml) tags
the tested `main` commit. [Publication](.github/workflows/publish.yml) uses
one tag for the GitHub Release, the combined API and UI image and the signed
[Web API chart](charts/web-api/README.md). System selects its own pinned
version of that chart.

## Source and contracts

| Directory | Responsibility |
| --- | --- |
| [crates/web-api](crates/web-api) | RPC handlers, browser sessions, Kubernetes authorization and bounded artifact reads |
| [ui](ui) | Vue application, development proxy and browser tests |
| [crates/api](crates/api) | Kubernetes resource types, status and admission validation |
| [crates/contracts](crates/contracts) | Serialized artifact types, canonical JSON, ranking and conversion reports |
| [crates/ingestion-validation](crates/ingestion-validation) | Table mappings, time zones, reader options and limits |
| [crates/artifact-storage](crates/artifact-storage) and [crates/s3](crates/s3) | Scoped object storage paths and refreshable cloud credentials |
| [crates/connector-control](crates/connector-control) | Provider discovery, endpoint selection and authenticated runtime connections |

Both browser and API use generated SDKs from
[control](https://buf.build/prokrust/control). The Rust client
uses [prokrust-connector-proto](https://github.com/prokrust-ai/connector-proto)
for the [connector](https://buf.build/prokrust/connector) wire
types, canonical encoding and runtime identities.
`Cargo.lock` and `ui/pnpm-lock.yaml` pin public downloads.
When updating a schema, record the full Buf commit in
[sdk.lock.json](sdk.lock.json), update the affected clients and refresh
the package lockfiles. For connector changes, pin the corresponding
`prokrust-connector-proto` crate version and full Git commit in
[Cargo.toml](Cargo.toml). Run `python3 scripts/check-sdk.py` to check
schema revisions, package origins and the connector protocol pin.

[OpenAPI](contracts/http/openapi.json) describes the native HTTP routes.
Check the documented operations against the source with
`python3 scripts/export-http-api.py --check`.

## Further reading

- [Namespace setup and table editing](docs/namespace-setup.md)
- [Snapshot lifecycle](docs/snapshot-lifecycle.md)
- [Training and prediction examples](docs/examples/README.md)
- [Using the browser UI](ui/README.md)

## License

The Prokrust code in this repository and the schemas in
[buf.build/prokrust/control](https://buf.build/prokrust/control)
and [buf.build/prokrust/connector](https://buf.build/prokrust/connector)
are licensed under [Apache-2.0](LICENSE). Third-party software and fonts
retain their own licenses. See [NOTICE](NOTICE).

# One-apply examples

Use an existing workspace namespace whose policy, artifact storage, execution RBAC,
source provider and runtimes are installed. The synthetic connector CRD/controller
and descriptor must be enabled. KServe is needed only for the endpoint branch.
These prerequisites can be temporarily unready; the product resources wait.

The examples request a 32-item maximum batch and a 30-second timeout. If the
workspace serving policy has lower caps, reduce the endpoint values before applying.

```sh
kubectl apply -n team-a -f docs/examples/one-apply-run.yaml
# Or, in a clean workspace, run the four-trial study journey:
kubectl apply -n team-a -f docs/examples/one-apply-study.yaml
```

Each bundle declares a connector, two tables, a graph, a query, a preparation,
training, batch prediction and an endpoint. Tables explicitly normalize the synthetic
CSV fields (`event_id` as Utf8 and `value` as Float64); the unused event timestamp
is omitted because this journey uses static features. No generated names, UIDs, digests,
status copies, hooks, sleeps or browser actions appear. Training references the
preparation immediately. The study has two candidates and two matched seeds;
consumers wait for its final winner, rather than consuming an intermediate trial.
Prediction and serving independently reference the desired graph input.

Watch `status.outputs.graphSnapshot` on `SnapshotPreparation/journey-data` and
`status.outputs.model` on the run or study. Activity shows declared dependency
edges before child execution. Missing dependencies wait; blocked conditions name
their cause. Resources are accepted independently, so applying a bundle is not an
atomic transaction. An endpoint without KServe does not block the batch branch.

Reapply the same bundle normally or with `--server-side`; bound inputs and committed
outputs remain stable. Both examples use shared names for their data definitions;
use a clean workspace or revisioned names to run them independently. Budgets are
small starting requests, not guaranteed fit or predicted usage. Platform policy,
licensed capacity and workload admission remain authoritative.

To reuse a separately produced table snapshot, replace exactly one alias entry:

```yaml
tables:
  events:
    snapshotTemplate: {}
  reference:
    snapshotRef:
      name: separately-published-reference
```

Missing referenced snapshots wait. Preparation never creates or retries that named
resource. Its publication must match the table and declared coverage; broader
coverage is not implicitly accepted. Per-template resources override
`execution.tableResources`. Ordinary bundles omit `control`; use current UID and
resourceVersion plus exact failed-build command identity for explicit controls.

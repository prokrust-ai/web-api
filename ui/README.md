# Prokrust browser UI

Vue 3, TypeScript and PrimeVue 4 with generated Connect clients. Data, Queries,
Activity and Settings are the main workspaces. Query pages group the definition,
training runs, models and predictions. All cluster state comes from the API;
mock records exist only in tests.

## Validation settings

A single run uses **Selection objective** to pick a checkpoint. A study uses
it to compare trials. Under **Model settings and compute budget**, choose
**Checkpoint metric** to select each trial's checkpoint independently.
Automatic follows the study objective when the model supports it and uses
validation loss otherwise.

Category ranking and link prediction can maximize NDCG@K or Recall@K. K
comes from the query. To keep loss-based selection and record ranking curves,
enable ranking reports. Ranking can substantially increase validation time.
An optional validation interval adds checks at multiples of the specified
optimizer step count. Epoch ends still trigger one check. Patience counts
checks, so review it when shortening the interval. Use **Step** on the chart
to see multiple checks within an epoch.

## Temporal link training

For a temporal link query, enable **Fit independent temporal experts**.
New runs and studies default to **IndependentTemporalV2 · Factorized** under
**Discovery model**. V2 uses compact history vectors and scores every eligible
destination on CPU by default. You can also select CUDA. For batch predictions
and online endpoints, use the exact graph snapshot from training.

Choose **IndependentTemporalV1 · Legacy** for dense discovery. Existing V1
drafts retain their selection. To move from V1 to V2, train a new model.
Both families use historical links and evaluate NDCG@K after fitting.
In a study, compare expert profiles across matched seeds. The first profile
is the baseline. With independent experts disabled, the model family remains
`HeteroCountTimeV2`.

For a run or study template, put these settings under `model`, use temporal
anchors and omit GPU requests and limits for CPU training. For V2 GPU training,
set `spec.execution.images.trainerCuda` on the workspace policy and select
**Add NVIDIA GPU**. Each run requires one CPU worker, one NVIDIA GPU in both
requests and limits, and positive discovery in every expert profile.

```yaml
family: IndependentTemporalV2
relationVisibility:
  targetRelation: HistoricalOnly
validationMetric: NdcgAtK
linkTraining:
  experts:
    repeat: 1
    discovery: 1
    seasonality: 1
```

Under **Model settings and compute budget**, the default draws uniform
negatives from unseen candidates and uses binary cross-entropy.

- **Mix in hard negatives** uses the previous epoch's scores to select about
  half the negative examples on rows with positive links after warmup. Set
  **Hard negative pool size** from 2 to 32. The form starts at 8. Larger pools
  increase scoring work. Empty rows retain uniform sampling.
- With **Include historical links on the target relation** enabled, choose
  **Uniform among all eligible candidates** or **Balance prior and unseen
  candidates** to include previous links that do not recur. Use these only
  when links may recur and the full target window is observed. Neither
  option mines hard negatives. The balanced option draws from both groups
  and fills unavailable slots from the other group.
- **Use pair frequency and recency** adds the count and recency of visible
  interactions to the learned link score. Select a sampler that can draw
  previous links to enable it for the history baseline.
- With historical links visible, **Use temporal link experts** enables
  independent **Repeat**, **Discovery** and **Seasonality** sliders. Each
  ranges from 0 to 1. The automatic sampler draws from all eligible
  non-targets. Set Repeat to zero for first-time links only, or Discovery
  to zero for repeat links only. Keep at least one of these positive.
  At positive values the model multiplies the learned odds of repeat versus
  first-time links by Repeat divided by Discovery. For example, 0.5 and 1
  halve the odds of repeats while keeping the specialist scores unchanged.
  Seasonality scales the learned seasonal share. Zero disables it.
- **Add expert profile** compares strengths across the same seeds and widths.
  All profiles must keep the same groups eligible. A control without experts
  is available when both groups are eligible. Two profiles plus that control,
  two widths and two seeds consume 12 of the 16 trials. A single run uses
  the first profile only.
- **Advanced feature scales** adjust inputs to the learned correction.
  Use 1000 for unchanged inputs and 0 to suppress a feature while retaining
  candidate eligibility. Recency scale must stay positive. Existing drafts
  with the earlier expert model can switch explicitly to the new controls.
- For batch predictions, open **Override temporal expert strengths** and
  select just the sliders to change. Supply an anchor time. Unchecked
  strengths inherit their fitted values. An override cannot activate a
  signal disabled at training time. The model remains unchanged.
- **Add pairwise ranking loss** compares positive and negative scores from
  the same observation alongside binary cross-entropy. Use NDCG@K or Recall@K
  for checkpoint selection. This applies to the study template and each grid
  variant. The sampled validation loss still reports binary cross-entropy.

The following fields belong under `spec.model` for a TrainingRun or
`spec.template.model` for a TrainingStudy. Use scheduled or event anchors
and a temporal split. Supply `hardPoolSize`
only when `negativeSampling` is `MixedHard`.

```yaml
validationMetric: NdcgAtK
linkTraining:
  negativeSampling: MixedHard
  hardPoolSize: 8
  loss: BprWithBce
```

To learn from prior links, use the following configuration. Replace
`Stratified` with `UniformEligible` to sample uniformly from all candidates
outside the target set.

```yaml
relationVisibility:
  targetRelation: HistoricalOnly
linkTraining:
  negativeSampling: Stratified
  pairFeatures: HistoryV1
```

## Batch and online prediction on a GPU

Predictions default to CPU. Keep CPU scoring for `IndependentTemporalV1`.
For `IndependentTemporalV2` or compatible link models with Last sampling,
open **Compute budget** and select **Use one NVIDIA GPU for scoring**.
Temporal link scoring supports pair history and temporal experts, including
batch strength overrides. For V2 GPU scoring, keep Discovery positive in
both the model and the batch. The workspace policy must expose a CUDA predictor image in
`spec.execution.images.batchPredictorCuda`. The worker needs one NVIDIA GPU
with compute capability 8.9 on an amd64 node.

The form copies the CPU and memory budget into `spec.predictorResources`
and adds matching `nvidia.com/gpu` requests and limits of `"1"`. Select a
compatible batch predictor placement or keep the workspace default.
Materialization keeps its CPU budget and placement.

For `IndependentTemporalV2` online endpoints, select a model with positive
Discovery. Requests can still override expert strengths. Configure
`spec.execution.images.modelServerCuda` on the workspace policy and select
**Use one NVIDIA GPU per serving replica**. Each serving replica receives
one GPU through matching `spec.resources` requests and limits. Choose a
compatible serving placement. For a published Model, the controller
verifies the family from the model manifest before deployment.

## Run locally

Requires Node 24+ and pnpm 12.18.0. Published protobuf clients are pinned in
`package.json`, the lockfile and `sdk.lock.json`.

```sh
cd ui
pnpm install --frozen-lockfile
pnpm dev
```

Open `http://127.0.0.1:5173/ui/`. Vite proxies authentication, control, source-profile
and performance RPCs to `http://127.0.0.1:8080`. Set `PROKRUST_API_PROXY` before
starting Vite to select a different development backend. The browser cannot
select an API URL. Run the API locally or explicitly port-forward the intended
cluster Service.

Sign in through a configured identity provider or enter a namespace and Kubernetes
bearer token. Bearer tokens stay in memory; OIDC uses the existing server session
and authorized workspace contexts. Disconnect aborts requests. Connecting does
not imply permission to every resource type, and the UI does not bypass Kubernetes
RBAC. Use TLS when exposing the application beyond loopback.

## Build and verify

```sh
pnpm format:check
pnpm test
pnpm build                  # includes strict vue-tsc checking
pnpm exec playwright install chromium
pnpm test:browser
```

Generated clients come from immutable BSR SDK packages; CI verifies their
provenance against `sdk.lock.json`. Browser tests use a deterministic mocked API
and do not create cluster workloads. PrimeVue and its theme are MIT licensed;
no commercial add-ons are used.

## Production

The Web API Dockerfile builds `ui/dist` and serves it at `/ui/` from
`PROKRUST_UI_DIR`. For a host build, set that variable to the absolute `ui/dist`
directory when launching `prokrust-web-api`; without it, the service stays API-only.

API and UI share the same origin. Routing must expose `/ui/`, `/auth/`, the
`/prokrust.api.v1alpha1.*`, `/prokrust.profile.v1.*` and `/prokrust.performance.v1.*` RPC paths, forwarding
Authorization where applicable. The UI uses history routes with server fallback;
resource links carry immutable identity pins when available. Existing server
security policy permits PrimeVue's runtime styles. The UI creates no additional
RoleBinding, credential mount or ingress.

## Workspaces

On phones, open **Menu** to switch workspaces, navigate the app, or sign out.
The same menu holds data collections, query sections and settings scopes.
On a query result, tap the query name to return to its list. **Actions** shows
full names, status, related links and controls. Result tabs stay on the page.
Larger screens keep the sidebar and show section links above the content.
**Refresh history** updates all lists for the query. Individual panels have
separate refresh controls for files, reports, performance and trial curves.

- **Data:** manage installed-provider connections, Table schemas and source
  selectors, Graph relationships, and immutable Table/Graph snapshots. Table
  details organize columns, source profiling, relationships and definition
  editing. Provider capabilities determine which inspection and profiling actions
  are available; FullScan requires explicit consent.
- **Queries** open on active training or the most recent result. Use **Definition**
  to edit PQL or inspect graph context. **Training**, **Models** and **Predictions**
  open the corresponding lists, including when viewing an individual result.
  Start a **New prediction** from the Predictions list or a model page. Starting
  from a model pins its identity. Ready batch predictions open on **Results**
  with ten preview rows per page. **Activity** opens the inspector for
  the current run, study or endpoint. A study compares its trials on
  shared axes and marks the controller's selection. Open a trial for its charts or
  a model for evaluation and a link to its source. Use **Details** to check inputs,
  configuration and identity. Available saved training history stays accessible
  from a retained model if its source run is gone.
- **Activity:** filter the loaded execution queue, inspect dependency groups,
  follow reported progress and open available execution actions or live Pod logs.
  Desktop details use an adjacent inspector; narrower screens use a dialog.
- **Settings:** workspace tabs contain artifact storage, policy and Ballista.
  Installation tabs contain licensing, DNS activation and installed connector
  providers. Administrative actions retain their API authorization requirements.

Open a ready online endpoint under **Predictions**. When the
[playground](../README.md#try-a-private-prediction) is enabled, expand
**Playground** to load the input requirements. Enter an entity ID and, for
temporal models, a UTC date and time with seconds or exact Unix nanoseconds.
**Run prediction** uses the snapshot alone.

If the endpoint accepts request context, enable event comparison and
choose one allowed table. Enter a JSON object for a single event. When
the table allows multiple rows, paste a JSON array or use **Add row** to
append a template. Each row needs its own new key, an event time at or
before the cutoff, foreign keys and enabled features. Quote nanosecond
times and large integer keys. For example, two events can reference the
same source and different targets.

```json
[
  { "id": 101, "source": 42, "target": 7, "ts": "1735689600000000000" },
  { "id": 102, "source": 42, "target": 8, "ts": "1735689600000000000" }
]
```

Use the field names in your table's template. The table's row limit and
the endpoint's byte limit apply to the whole list. **Reset rows** replaces
the list with one template using the current entity and time.
**Compare predictions** shows the baseline alongside one prediction
that includes all the events together. For rankings, **New** and
**Dropped** mean entering or leaving the returned list. The browser
clears the inputs and results when you leave the endpoint.

The **Inference URL** section lets you copy the cluster-local URL
and Python 3 example. **View model** opens the pinned model by its Kubernetes
name, even when its display title matches the endpoint. Web derives the URL
from the endpoint's KServe service reference and standard predictor DNS. Run
the example from a pod with network access to the predictor. Replace the
entity ID and, for temporal models, the observation time in Unix nanoseconds.
If request context is enabled, supply a row matching an allowed event table
to compare a new event with the snapshot at the same cutoff.

Resource inventories search and filter loaded records, with explicit pagination.
Definition updates preserve UID/resource-version concurrency checks. Draft guards
and review dialogs remain active across navigation; destructive actions require
confirmation. Failed watches retain explicit refresh. During training, **Live logs** opens the same viewer from a run or from
Activity. It combines available `main` containers, prefixes each line with its
source and keeps a bounded tail of up to 200,000 characters.

Use the pencil to set a [display title](../docs/namespace-setup.md#resource-titles).
Clearing a title restores the default. A model defaults to the source run name
or the study, candidate and seed when the trial can be identified. Use the
Kubernetes name in resource references and deletion confirmations.

Snapshot preparation shows the selected inputs, coverage and current build
evidence before creation. Published previews retain exact strings for 64-bit IDs,
counts and nanosecond timestamps. The UI requests 50 rows per page within one
manifest-selected file. API limits remain authoritative: 16 MiB per file, 32 MiB
decoded Parquet, 100 preview rows/1 MiB response and two active reads. Downloads
verify stream identity, offsets, size, terminal success and checksum before saving.
No partial download is saved. Conversion and evaluation reports preserve their
original data and distinguish successful publications from failure diagnostics.

## Licensing and resource state

Lists and details show current-generation admission conditions. Capacity waits
and activation/renewal waits retain distinct labels and scoped messages. Existing
admitted jobs and inference may continue during licensing outages.

Installation settings show allowance, reservations, observed limits and workload
attribution at the authorized scope. Failed or stale reports retain last-known
values while current usage/admission is marked unknown. DNS activation and
installation-wide reporting use the existing administrative API and its access
checks; they do not grant access by being visible. See the root README for named
ConfigMap RBAC and accounting semantics.

## Appearance and workspace checks

Open Settings → Browser to choose Light, Dark, or System. The browser stores the preference
locally. System follows operating-system changes. Signed-in users can open Browser and
Installation settings before selecting a workspace. Installation data requires an authorized
context. Shared semantic colors
in `src/style.css` also drive graph nodes, charts, overlays, and native controls.
Wordmarks and favicon files in `public/` come from the approved Prokrust brand kit.

`pnpm test:browser` exercises the full application, including the provider catalog,
Table and Graph editing, snapshot preparation and results, query workspaces,
training, predictions, Activity, workspace and installation settings, and
authentication. Theme checks cover system following, saved preferences and readable
surfaces. The native check installs the pinned Playwright Chromium headless shell
and runs the full suite with two workers.

## Ranking diagnostics

Final evaluation on ranking tasks shows recall among rows containing at least
one target, observed hits compared with a uniform random ranking, and the
number of distinct source–target pairs also seen as training positives.
Expand **Breakdown by source history** to compare sources with positive training
targets, negative examples only, and no training examples. A hit can recur on
different dates. Pair overlap counts that pair once. A split with no targets has
undefined nonempty recall and lift. Test diagnostics appear only for full evaluation.

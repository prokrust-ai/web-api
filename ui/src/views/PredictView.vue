<script setup lang="ts">
import ExpertStrengths from '../components/ExpertStrengths.vue'
import { hasStrengths, validateStrengths, type Strengths } from '../training-options'
import { requestContext } from '../observation-inputs'
import PodPlacement from '../components/PodPlacement.vue'
import { placementFields, usePlacementPolicy } from '../placement'
import { protectContextDraft } from '../context-drafts'
import { fieldHelp } from '../field-help'
import FieldHelp from '../components/FieldHelp.vue'

import { computed, ref, reactive, watch, onScopeDispose } from 'vue'
import { Code, ConnectError } from '@connectrpc/connect'
import type { JsonObject } from '@bufbuild/protobuf'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import InputNumber from 'primevue/inputnumber'
import ResourceBudget from '../components/ResourceBudget.vue'
import Select from 'primevue/select'
import Message from 'primevue/message'
import ResourcePicker from '../components/ResourcePicker.vue'
import ConnectionPicker from '../components/ConnectionPicker.vue'
import {
  destinationReference,
  verifyDestinationConnection,
  type DestinationReference,
} from '../prediction-destination'
import ResourceList from '../components/ResourceList.vue'
import QueryCreateButton from '../components/QueryCreateButton.vue'
import ResourceDetail from '../components/ResourceDetail.vue'
import ReviewCreate from '../components/ReviewCreate.vue'
import UiIcon from '../components/UiIcon.vue'
import { session, resourceApi, providerCatalog, options, errorText } from '../api'
import { useRoute, useRouter, onBeforeRouteLeave, onBeforeRouteUpdate } from 'vue-router'
import { queryResourceLocation, queryListLocation } from '../query-resource-navigation'
import { useQueryContext } from '../query-context'
import { field, object, ready, text } from '../resources'
import { sourceIntent, validateInputSources, type SourceKind } from '../source-selection'
import InputSourcePicker from '../components/InputSourcePicker.vue'
import { validName, defaultResourceBudget, validateLicensedResources, timestamp } from '../forms'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const route = useRoute(),
  router = useRouter()
const context = useQueryContext()
const namespace = session.namespace
const { policy } = usePlacementPolicy()
const opening = computed(() => typeof route.params.resourceName === 'string')
const controller = new AbortController()
onScopeDispose(() => controller.abort())
const mode = ref<'PredictionRun' | 'InferenceEndpoint'>('PredictionRun'),
  model = ref<Resource>(),
  snapshot = ref<Resource>(),
  scoringQuery = ref<Resource>(),
  selected = ref<Resource>(),
  selectedKind = ref<'PredictionRun' | 'InferenceEndpoint'>('PredictionRun')
const formVisible = ref(route.query.create === '1'),
  review = ref(false),
  error = ref(''),
  spec = ref<JsonObject>({}),
  revision = ref(0)
const f = reactive({
  name: '',
  model: text(route.query.model) || (context ? '' : session.model),
  modelKind: 'Model' as SourceKind,
  snapshot: context ? '' : session.snapshot,
  snapshotKind: 'GraphSnapshot' as SourceKind,
  query: '',
  population: 'GeneratedMissing',
  anchor: '',
  expertOverrides: {} as Strengths,
  partitions: 1,
  destinationType: 'Working storage',
  destinationConnection: undefined as DestinationReference | undefined,
  stagingConnection: undefined as DestinationReference | undefined,
  destinationPrefix: '',
  destinationDataset: '',
  destinationTable: '',
  destinationWriteMode: 'WriteIfEmpty',
  predictorPlacement: '',
  cudaPredictor: false,
  cudaServing: false,
  servingPlacement: '',
  materializationPlacement: '',
  resources: defaultResourceBudget(),
  min: 1,
  max: 1,
  timeout: 60,
  batch: 100,
  context: {
    enabled: false,
    tables: [{ alias: '', maxRows: 32 }],
    maxBytes: 65536,
    maxStalenessSeconds: 0,
    excludeContextCandidates: false,
  },
})
const selectedModelTask = computed(() =>
  f.modelKind === 'Model' && model.value?.name === f.model ? text(model.value.spec?.task) : '',
)
// Model resources expose the task only. The controller checks their verified manifest.
const modelFamily = computed(() => {
  if (!model.value || model.value.name !== f.model) return ''
  const path = f.modelKind === 'TrainingStudy' ? 'template.model.family' : 'model.family'
  return text(field(model.value.spec, path))
})
// Study winners and published artifacts are resolved by the controller.
const noDiscovery = computed(
  () =>
    modelFamily.value === 'IndependentTemporalV2' &&
    f.modelKind === 'TrainingRun' &&
    field(model.value?.spec, 'model.linkTraining.experts.discovery') === 0,
)
const batchGpuProblem = computed(() => {
  if (modelFamily.value === 'IndependentTemporalV1')
    return 'IndependentTemporalV1 requires CPU scoring.'
  if (
    noDiscovery.value ||
    (modelFamily.value === 'IndependentTemporalV2' && f.expertOverrides.discovery === 0)
  )
    return 'GPU scoring for IndependentTemporalV2 requires positive Discovery in the trained model and batch.'
  if (!policy.value.cudaPredictor)
    return 'GPU scoring requires a CUDA predictor image in the workspace policy.'
  return ''
})
const servingGpuProblem = computed(() => {
  if (!policy.value.cudaServing)
    return 'GPU serving requires a CUDA model server image in the workspace policy.'
  if (modelFamily.value === 'IndependentTemporalV2' && !noDiscovery.value) return ''
  if (!modelFamily.value && selectedModelTask.value === 'TemporalLinkPrediction') return ''
  return 'GPU serving requires IndependentTemporalV2 with positive Discovery.'
})
const canUseContext = computed(
  () => !['StaticLinkPrediction', 'Forecast'].includes(selectedModelTask.value),
)
const canExcludeCandidates = computed(
  () => !selectedModelTask.value || selectedModelTask.value === 'TemporalLinkPrediction',
)
watch([() => f.model, () => f.modelKind], () => {
  f.expertOverrides = {}
})
watch(selectedModelTask, () => {
  if (!canExcludeCandidates.value) f.expertOverrides = {}
  if (!canUseContext.value) f.context.enabled = false
  if (!canExcludeCandidates.value) f.context.excludeContextCandidates = false
})
watch(
  () => f.destinationType,
  () => {
    f.destinationConnection = undefined
    f.stagingConnection = undefined
    destination.value = undefined
    staging.value = undefined
  },
)
let routeController = new AbortController()
onScopeDispose(() => routeController.abort())
async function openRoutePrediction() {
  routeController.abort()
  const current = (routeController = new AbortController())
  selected.value = undefined
  error.value = ''
  review.value = false
  formVisible.value = route.query.create === '1'
  const name = route.params.resourceName
  const uid = route.query.uid
  const kind = route.params.predictionType === 'endpoint' ? 'InferenceEndpoint' : 'PredictionRun'
  if (formVisible.value && typeof route.query.model === 'string' && f.model !== route.query.model) {
    f.model = route.query.model
    model.value = undefined
    initialForm = JSON.stringify(f)
  }
  if (typeof name !== 'string') return
  formVisible.value = false
  try {
    const r = await resourceApi[kind].get({ namespace, name }, options(current.signal))
    if (current.signal.aborted) return
    if (uid && uid !== r.uid)
      throw new Error(
        'This prediction resource was replaced. Select its current identity from the list.',
      )
    if (context) {
      await context.refresh()
      if (current.signal.aborted) return
      if (!context.rows.value[kind]?.some((row) => row.uid === r.uid))
        throw new Error('This prediction resource is not associated with the selected query.')
    }
    selected.value = r
    selectedKind.value = kind
    if (!uid) void router.replace(queryResourceLocation(kind, r, context))
  } catch (cause) {
    if (!current.signal.aborted) error.value = errorText(cause)
  }
}
function select(r: Resource, k: 'PredictionRun' | 'InferenceEndpoint') {
  void router.push(queryResourceLocation(k, r, context))
}
function createPrediction() {
  void router.push(queryListLocation('predictions', context, { create: '1' }))
}
function close() {
  void router.push(queryListLocation('predictions', context))
}
async function saved(r: Resource) {
  review.value = false
  initialForm = JSON.stringify(f)
  revision.value++
  // A future producer may not yet have query lineage. Keep that accepted
  // intent inspectable without claiming an association the API cannot verify.
  if (context) await context.refresh()
  const scope = context?.rows.value[mode.value]?.some((row) => row.uid === r.uid)
    ? context
    : undefined
  void router.replace(queryResourceLocation(mode.value, r, scope))
}
const destination = ref<Resource>()
const staging = ref<Resource>()
function useArtifactStaging() {
  f.stagingConnection = undefined
  staging.value = undefined
}
let reviewedDestination: Resource | undefined
let reviewedStaging: Resource | undefined
function predictionDestination(): JsonObject {
  const type = f.destinationType
  const connectionRef = destinationReference(f.destinationConnection, destination.value)
  reviewedDestination = destination.value
  reviewedStaging = undefined
  if (type === 'BigQuery') {
    if (!f.destinationDataset || !f.destinationTable)
      throw new Error('Destination dataset and table are required.')
    reviewedStaging = staging.value
    return {
      type,
      connectionRef,
      ...(f.stagingConnection
        ? { stagingConnectionRef: destinationReference(f.stagingConnection, staging.value) }
        : {}),
      dataset: f.destinationDataset,
      table: f.destinationTable,
      writeMode: f.destinationWriteMode,
    }
  }
  if (
    !f.destinationPrefix ||
    f.destinationPrefix.startsWith('/') ||
    f.destinationPrefix.split('/').some((x) => x === '.' || x === '..')
  )
    throw new Error('Enter a relative destination prefix without dot segments.')
  return { type, connectionRef, prefix: f.destinationPrefix }
}
async function validateBeforeCreate(reviewed: JsonObject) {
  for (const [path, selected] of [
    ['output.destination.connectionRef', reviewedDestination],
    ['output.destination.stagingConnectionRef', reviewedStaging],
  ] as const) {
    const reference = field(reviewed, path)
    if (!reference) continue
    if (!selected) throw new Error('Select the destination connection and review again.')
    const current = await providerCatalog.getSourceConnection(
      {
        namespace,
        type: {
          apiVersion: text(field(reference, 'apiVersion')),
          kind: text(field(reference, 'kind')),
        },
        name: text(field(reference, 'name')),
      },
      options(controller.signal),
    )
    verifyDestinationConnection(selected, current)
  }
  if (field(reviewed, 'queryRef.name')) {
    const current = await resourceApi.PredictionQuery.get(
      { namespace, name: text(field(reviewed, 'queryRef.name')) },
      options(controller.signal),
    )
    if (
      !reviewedQuery ||
      current.uid !== reviewedQuery.uid ||
      current.generation !== reviewedQuery.generation ||
      !ready(current)
    )
      throw new Error('Scoring query changed or is not ready. Select it and review again.')
  }
  if (context) {
    await context.refresh()
    const kind = text(field(reviewed, 'modelSource.kind')) as SourceKind
    const name = text(field(reviewed, 'modelSource.name'))
    let producer: Resource | undefined
    try {
      producer = await resourceApi[kind].get({ namespace, name }, options(controller.signal))
    } catch (cause) {
      if (!(cause instanceof ConnectError) || cause.code !== Code.NotFound) throw cause
      // Forward references remain valid API intent. Their query association can
      // only be established after the future producer exists.
      if (field(reviewed, 'modelSource.expected.producerUid')) throw cause
    }
    if (producer && !context.rows.value[kind]?.some((r) => r.uid === producer!.uid))
      throw new Error('Select a model source associated with this query and review again.')
  }
  await validateInputSources(reviewed, controller.signal)
}
let reviewedQuery: { uid: string; generation: bigint } | undefined
function build() {
  try {
    if (
      context &&
      model.value &&
      !context.rows.value[f.modelKind]?.some(
        (r) => r.uid === model.value?.uid && r.name === f.model,
      )
    )
      throw new Error('Choose a model source associated with this query.')
    if (
      route.query.modelUid &&
      f.model === route.query.model &&
      model.value?.uid !== route.query.modelUid
    )
      throw new Error('Selected model identity changed. Select the current model.')
    validName(f.name)
    validName(f.model)
    validName(f.snapshot)
    const base = {
      modelSource: sourceIntent(f.modelKind, f.model, model.value),
      graphSnapshotSource: sourceIntent(f.snapshotKind, f.snapshot, snapshot.value),
      resources: validateLicensedResources(f.resources),
    }
    const gpu = 'nvidia.com/gpu'
    const requests = object(base.resources.requests)
    const limits = object(base.resources.limits)
    if (Object.hasOwn(requests, gpu) || Object.hasOwn(limits, gpu))
      throw new Error(
        'Remove nvidia.com/gpu from the shared budget and use the GPU scoring option.',
      )
    const cudaResources = () => ({
      requests: { ...requests, [gpu]: '1' },
      limits: { ...limits, [gpu]: '1' },
    })
    if (mode.value === 'PredictionRun') {
      if (f.cudaPredictor && batchGpuProblem.value) throw new Error(batchGpuProblem.value)
      if (f.anchor) timestamp(f.anchor, 'Anchor time')
      if (hasStrengths(f.expertOverrides)) {
        if (!f.anchor) throw new Error('Set an anchor time to override temporal experts.')
        validateStrengths(f.expertOverrides)
      }
      if (
        f.query &&
        (!scoringQuery.value || scoringQuery.value.name !== f.query || !ready(scoringQuery.value))
      )
        throw new Error('Select a ready scoring query.')
      reviewedQuery =
        f.query && scoringQuery.value
          ? { uid: scoringQuery.value.uid, generation: scoringQuery.value.generation }
          : undefined
      spec.value = {
        ...base,
        ...(f.cudaPredictor ? { predictorResources: cudaResources() } : {}),
        ...placementFields(
          'predictor',
          f.predictorPlacement,
          'placementTemplateRef',
          f.cudaPredictor,
        ),
        ...placementFields(
          'materialization',
          f.materializationPlacement,
          'materializationPlacementTemplateRef',
        ),
        ...(f.query ? { queryRef: { name: f.query } } : {}),
        ...(f.population === 'AllEligible' ? { population: 'AllEligible' } : {}),
        output: {
          format: 'Parquet',
          partitionCount: f.partitions,
          ...(f.destinationType !== 'Working storage'
            ? { destination: predictionDestination() }
            : {}),
        },
        ...(f.anchor ? { anchorTime: f.anchor } : {}),
        ...(hasStrengths(f.expertOverrides) ? { expertOverrides: { ...f.expertOverrides } } : {}),
      }
    } else {
      if (f.cudaServing && servingGpuProblem.value) throw new Error(servingGpuProblem.value)
      if (f.min > f.max) throw new Error('Maximum replicas must be at least the minimum.')
      spec.value = {
        ...base,
        ...(f.cudaServing ? { resources: cudaResources() } : {}),
        ...placementFields('serving', f.servingPlacement, 'placementTemplateRef', f.cudaServing),
        deploymentMode: 'Standard',
        replicas: { min: f.min, max: f.max },
        timeoutSeconds: f.timeout,
        maxBatchSize: f.batch,
        ...requestContext(f.context),
      }
    }
    error.value = ''
    review.value = true
  } catch (e) {
    error.value = (e as Error).message
  }
}
let initialForm = JSON.stringify(f)
const hasDraft = () => formVisible.value && (review.value || JSON.stringify(f) !== initialForm)
protectContextDraft(hasDraft)
function confirmLeave() {
  if (!hasDraft()) return true
  if (!window.confirm('Leave predictions? Unsaved changes will be lost.')) return false
  Object.assign(f, JSON.parse(initialForm))
  model.value = undefined
  snapshot.value = undefined
  scoringQuery.value = undefined
  review.value = false
  return true
}
onBeforeRouteLeave(confirmLeave)
onBeforeRouteUpdate((to) => {
  if (
    context &&
    (to.params.queryName !== route.params.queryName || to.query.queryUid !== route.query.queryUid)
  )
    return true
  return confirmLeave()
})
watch(
  [() => route.path, () => route.query.uid, () => route.query.create, () => route.query.model],
  openRoutePrediction,
  { immediate: true },
)
</script>
<template>
  <RouterLink
    v-if="!context && (opening || formVisible)"
    :to="queryListLocation('predictions', context)"
    class="back-link predictions-back"
    aria-label="Back to predictions"
  >
    <UiIcon name="back" /> Predictions
  </RouterLink>
  <div v-if="!opening" class="page-heading">
    <div>
      <component :is="context ? 'h2' : 'h1'">{{
        formVisible ? 'New prediction' : 'Predictions'
      }}</component>
      <p v-if="!formVisible">Run batch scoring jobs or deploy models as online endpoints.</p>
    </div>
    <QueryCreateButton v-if="!formVisible" label="New prediction" @click="createPrediction" />
  </div>
  <template v-if="opening">
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <ResourceDetail
      v-else-if="selected"
      :key="selected.uid"
      :resource="selected"
      :kind="selectedKind"
      :result-navigation="!!context"
      @updated="selected = $event"
      @close="close"
    />
    <p v-else class="muted" role="status">Opening prediction…</p>
  </template>
  <div v-else :class="{ 'prediction-layout': formVisible && !context }">
    <form v-if="formVisible" class="panel prediction-form" @submit.prevent="build">
      <div class="actions" role="group" aria-label="Prediction type">
        <Button
          label="Batch prediction"
          type="button"
          :outlined="mode !== 'PredictionRun'"
          :aria-pressed="mode === 'PredictionRun'"
          @click="mode = 'PredictionRun'"
        >
          <template #icon><UiIcon name="data" /></template>
        </Button>
        <Button
          label="Online endpoint"
          type="button"
          :outlined="mode !== 'InferenceEndpoint'"
          :aria-pressed="mode === 'InferenceEndpoint'"
          @click="mode = 'InferenceEndpoint'"
        >
          <template #icon><UiIcon name="activity" /></template>
        </Button>
      </div>
      <p class="prediction-mode-description muted">
        {{
          mode === 'PredictionRun'
            ? 'Score a population and publish the results as Parquet files.'
            : 'Deploy a continuously running KServe endpoint for online scoring.'
        }}
      </p>
      <section class="prediction-section" aria-labelledby="prediction-inputs-heading">
        <h3 id="prediction-inputs-heading">Inputs</h3>
        <div class="field">
          <label for="prediction-name"
            ><span>Name<FieldHelp :label="'Name'" :text="fieldHelp('Name')" /></span></label
          ><InputText
            :aria-label="'Name'"
            id="prediction-name"
            v-model="f.name"
            placeholder="revenue-october"
            required
          />
        </div>
        <InputSourcePicker
          id="prediction-model"
          v-model="f.model"
          v-model:kind="f.modelKind"
          :kinds="['Model', 'TrainingRun', 'TrainingStudy']"
          label="Model input"
          @selected="model = $event"
        />
        <small v-if="context && f.model && !model" class="muted"
          >A future model source is allowed. The request remains available in Activity until its
          query can be resolved.</small
        >
        <InputSourcePicker
          id="prediction-snapshot"
          v-model="f.snapshot"
          v-model:kind="f.snapshotKind"
          :kinds="['GraphSnapshot', 'SnapshotPreparation']"
          label="Scoring graph input"
          @selected="snapshot = $event"
        />
      </section>
      <template v-if="mode === 'PredictionRun'">
        <section class="prediction-section" aria-labelledby="prediction-scoring-heading">
          <h3 id="prediction-scoring-heading">Scoring</h3>
          <div class="field">
            <ResourcePicker
              id="prediction-query"
              v-model="f.query"
              kind="PredictionQuery"
              label="Optional scoring query"
              ready-only
              unscoped
              clearable
              @selected="scoringQuery = $event"
            />
            <small class="muted"
              >Leave empty to use the model's training query. The server checks that a selected
              query is compatible with the model and graph.</small
            >
          </div>
          <div class="form-grid">
            <div class="field">
              <label for="prediction-population">Static node population</label>
              <Select
                input-id="prediction-population"
                aria-label="Static node population"
                v-model="f.population"
                :options="[
                  { label: 'Only missing labels (default)', value: 'GeneratedMissing' },
                  { label: 'All eligible rows', value: 'AllEligible' },
                ]"
                option-label="label"
                option-value="value"
              />
              <small class="muted"
                >For static node queries, include already-labeled rows when needed. Temporal and
                link queries use their eligible population.</small
              >
            </div>
            <div class="field">
              <label for="prediction-anchor"
                ><span
                  >Anchor time (UTC, temporal queries only)<FieldHelp
                    :label="'Anchor time (UTC, temporal queries only)'"
                    :text="fieldHelp('Anchor time (UTC, temporal queries only)')" /></span></label
              ><InputText
                :aria-label="'Anchor time (UTC, temporal queries only)'"
                id="prediction-anchor"
                v-model="f.anchor"
                placeholder="2026-10-01T00:00:00Z"
              /><small class="muted"
                >Required for temporal models; leave empty for static models. The server verifies
                compatibility.</small
              >
            </div>
          </div>
        </section>
        <details v-if="canExcludeCandidates" class="prediction-section">
          <summary>Override temporal expert strengths</summary>
          <p class="muted">
            For a temporal link model trained with three experts, select only the strengths to
            change for this batch. Unchecked strengths inherit their trained values. A signal
            trained at zero stays disabled. The server checks model compatibility before scoring.
          </p>
          <ExpertStrengths
            :values="f.expertOverrides"
            partial
            @change="f.expertOverrides = $event"
          />
        </details>
        <section class="prediction-section" aria-labelledby="prediction-output-heading">
          <h3 id="prediction-output-heading">Output</h3>
          <div class="form-grid">
            <div class="field">
              <label for="partitions"
                ><span
                  >Output partitions<FieldHelp
                    :label="'Output partitions'"
                    :text="fieldHelp('Output partitions')" /></span></label
              ><InputNumber
                :aria-label="'Output partitions'"
                input-id="partitions"
                v-model="f.partitions"
                :min="1"
                :max="1024"
                :use-grouping="false"
              />
            </div>
            <div class="field">
              <label for="prediction-destination-type"
                ><span
                  >Save results to<FieldHelp
                    :label="'Save results to'"
                    :text="fieldHelp('Save results to')" /></span></label
              ><Select
                :aria-label="'Save results to'"
                input-id="prediction-destination-type"
                v-model="f.destinationType"
                :options="['Working storage', 'S3', 'GCS', 'BigQuery']"
              />
            </div>
          </div>
          <template v-if="f.destinationType !== 'Working storage'">
            <ConnectionPicker
              :key="f.destinationType"
              v-model="f.destinationConnection"
              :backend="f.destinationType"
              label="Destination connection"
              @selected="destination = $event"
            />
            <ConnectionPicker
              v-if="f.destinationType === 'BigQuery'"
              key="bigquery-staging"
              v-model="f.stagingConnection"
              backend="GCS"
              label="GCS staging connection (optional)"
              @selected="staging = $event"
            />
            <Button
              v-if="f.destinationType === 'BigQuery' && f.stagingConnection"
              label="Use working storage for staging"
              text
              @click="useArtifactStaging"
            />
            <small v-if="f.destinationType === 'BigQuery'" class="muted">
              Leave staging empty to use GCS working storage. Select a GCS connection when working
              storage uses S3.
            </small>
            <div v-if="f.destinationType !== 'BigQuery'" class="field">
              <label for="prediction-destination-prefix"
                ><span
                  >Destination prefix<FieldHelp
                    :label="'Destination prefix'"
                    :text="fieldHelp('Destination prefix')" /></span></label
              ><InputText
                :aria-label="'Destination prefix'"
                id="prediction-destination-prefix"
                v-model="f.destinationPrefix"
                required
              /><small class="muted"
                >Results are published under a unique prefix for this run.</small
              >
            </div>
            <div v-else class="form-grid">
              <div class="field">
                <label for="prediction-destination-dataset"
                  ><span
                    >Dataset<FieldHelp
                      :label="'Dataset'"
                      :text="fieldHelp('Dataset')" /></span></label
                ><InputText
                  :aria-label="'Dataset'"
                  id="prediction-destination-dataset"
                  v-model="f.destinationDataset"
                  required
                />
              </div>
              <div class="field">
                <label for="prediction-destination-table"
                  ><span
                    >Table<FieldHelp :label="'Table'" :text="fieldHelp('Table')" /></span></label
                ><InputText
                  :aria-label="'Table'"
                  id="prediction-destination-table"
                  v-model="f.destinationTable"
                  required
                />
              </div>
              <div class="field">
                <label for="prediction-write-mode"
                  ><span
                    >Write mode<FieldHelp
                      :label="'Write mode'"
                      :text="fieldHelp('Write mode')" /></span></label
                ><Select
                  :aria-label="'Write mode'"
                  input-id="prediction-write-mode"
                  v-model="f.destinationWriteMode"
                  :options="['WriteIfEmpty', 'Append', 'Overwrite']"
                />
              </div>
            </div>
            <small class="muted"
              >Export uses the destination connection's Kubernetes service account. Computed results
              remain available in working storage.</small
            >
          </template>
          <p class="prediction-note">
            <UiIcon name="book" /><span
              >Published Parquet files are immutable. Browser previews and downloads support files
              up to 16 MiB.</span
            >
          </p>
        </section>
      </template>
      <section v-else class="prediction-section" aria-labelledby="prediction-serving-heading">
        <h3 id="prediction-serving-heading">Serving</h3>
        <div class="form-grid">
          <div
            v-for="(label, key) in {
              min: 'Minimum replicas',
              max: 'Maximum replicas',
              timeout: 'Timeout seconds',
              batch: 'Maximum batch size',
            }"
            :key="key"
            class="field"
          >
            <label :for="'endpoint-' + key"
              ><span>{{ label }}<FieldHelp :label="label" :text="fieldHelp(label)" /></span></label
            ><InputNumber
              :aria-label="label"
              :input-id="'endpoint-' + key"
              v-model="f[key]"
              :min="key === 'min' ? 0 : 1"
              :use-grouping="false"
            />
          </div>
        </div>
        <div class="field">
          <label for="context-enabled">
            <input
              id="context-enabled"
              v-model="f.context.enabled"
              type="checkbox"
              :disabled="!canUseContext"
            />
            Allow request context
          </label>
          <small class="muted"
            >Each example can include new facts for its entity. Use a temporal model other than a
            forecast. Link models require historical target links.</small
          >
        </div>
        <template v-if="f.context.enabled">
          <div v-for="(table, index) in f.context.tables" :key="index" class="form-grid">
            <div class="field">
              <label :for="'context-alias-' + index">Context table alias {{ index + 1 }}</label>
              <InputText
                :id="'context-alias-' + index"
                v-model="table.alias"
                placeholder="order_items"
                required
                maxlength="63"
              />
            </div>
            <div class="field">
              <label :for="'context-rows-' + index">Maximum rows for table {{ index + 1 }}</label>
              <InputNumber
                :input-id="'context-rows-' + index"
                v-model="table.maxRows"
                :min="1"
                :max="1024"
                :use-grouping="false"
              />
            </div>
            <div v-if="f.context.tables.length > 1" class="actions">
              <Button
                type="button"
                outlined
                label="Remove table"
                :aria-label="'Remove table ' + (index + 1)"
                @click="f.context.tables.splice(index, 1)"
              />
            </div>
          </div>
          <div class="actions">
            <Button
              type="button"
              outlined
              label="Add context table"
              :disabled="f.context.tables.length >= 16"
              @click="f.context.tables.push({ alias: '', maxRows: 32 })"
            />
          </div>
          <div class="form-grid">
            <div class="field">
              <label for="context-bytes">Maximum context bytes</label>
              <InputNumber
                input-id="context-bytes"
                v-model="f.context.maxBytes"
                :min="1"
                :max="1048576"
                :use-grouping="false"
              />
              <small class="muted"
                >The byte limit covers all examples in one request. Row limits apply to each example
                separately.</small
              >
            </div>
            <div class="field">
              <label for="context-staleness">Maximum staleness in seconds</label>
              <InputNumber
                input-id="context-staleness"
                v-model="f.context.maxStalenessSeconds"
                :min="0"
                :max="2592000"
                :use-grouping="false"
              />
              <small class="muted"
                >Zero requires complete graph history. Positive values allow predictions this far
                beyond the graph’s coverage end.</small
              >
            </div>
          </div>
          <div v-if="canExcludeCandidates" class="field">
            <label for="exclude-context-candidates">
              <input
                id="exclude-context-candidates"
                type="checkbox"
                v-model="f.context.excludeContextCandidates"
              />
              Exclude candidates in submitted facts
            </label>
            <small class="muted"
              >For link prediction only. Exclude candidates referenced on the target relation before
              selecting the top results.</small
            >
          </div>
        </template>
        <p class="prediction-note">
          <UiIcon name="book" /><span>Standard deployment requires cluster serving support.</span>
        </p>
      </section>
      <details class="prediction-budget">
        <summary>Compute budget</summary>
        <div class="field">
          <ResourceBudget licensed v-model="f.resources" label="Prediction resource budget" />
          <template v-if="mode === 'PredictionRun'">
            <div class="field">
              <label for="cuda-predictor">
                <input
                  id="cuda-predictor"
                  v-model="f.cudaPredictor"
                  type="checkbox"
                  :disabled="!!batchGpuProblem && !f.cudaPredictor"
                />
                Use one NVIDIA GPU for scoring
              </label>
              <small v-if="batchGpuProblem" class="muted">{{ batchGpuProblem }}</small>
              <small v-else class="muted">
                Use IndependentTemporalV2 with positive Discovery or a compatible link model with
                Last sampling. Scoring adds one NVIDIA GPU to the CPU and memory budget.
                Materialization stays on CPU.
              </small>
            </div>
            <PodPlacement v-model="f.predictorPlacement" role="predictor" :cuda="f.cudaPredictor" />
            <PodPlacement v-model="f.materializationPlacement" role="materialization" />
          </template>
          <template v-else>
            <div class="field">
              <label for="cuda-serving">
                <input
                  id="cuda-serving"
                  v-model="f.cudaServing"
                  type="checkbox"
                  :disabled="!!servingGpuProblem && !f.cudaServing"
                />
                Use one NVIDIA GPU per serving replica
              </label>
              <small v-if="servingGpuProblem" class="muted">{{ servingGpuProblem }}</small>
              <small v-else class="muted">
                Choose IndependentTemporalV2 with positive Discovery. The controller checks the
                published model before deployment.
              </small>
            </div>
            <PodPlacement v-model="f.servingPlacement" role="serving" :cuda="f.cudaServing" />
          </template>
        </div>
      </details>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
      <footer class="actions prediction-footer">
        <Button label="Cancel" type="button" severity="secondary" text @click="close" />
        <Button
          type="submit"
          :label="mode === 'PredictionRun' ? 'Review batch prediction' : 'Review endpoint'"
          icon-pos="right"
        >
          <template #icon><UiIcon name="arrow" /></template>
        </Button>
      </footer>
    </form>
    <div
      v-if="!context || !formVisible"
      class="prediction-inventory"
      :class="{ 'is-sidebar': formVisible }"
    >
      <ResourceList
        kind="PredictionRun"
        title="Batch runs"
        :revision="revision"
        @select="select($event, 'PredictionRun')"
      /><ResourceList
        kind="InferenceEndpoint"
        title="Endpoints"
        :revision="revision"
        @select="select($event, 'InferenceEndpoint')"
      />
    </div>
  </div>
  <ReviewCreate
    v-model="review"
    :kind="mode"
    :name="f.name"
    :spec="spec"
    :validate-before-create="validateBeforeCreate"
    @saved="saved"
  />
</template>

<style scoped>
.predictions-back {
  margin-bottom: 1rem;
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
}
.predictions-back:hover {
  text-decoration: underline;
}
.prediction-layout {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(310px, 0.54fr);
  align-items: start;
  gap: 1rem;
}
.prediction-inventory {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 30rem), 1fr));
  align-items: start;
  gap: 1rem;
  min-width: 0;
}
.prediction-inventory.is-sidebar {
  grid-template-columns: minmax(0, 1fr);
}
.prediction-form,
.prediction-section {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 0.9rem;
}
.prediction-section {
  border-top: 1px solid var(--color-border);
  padding-top: 1rem;
}
.prediction-section h3,
.prediction-mode-description {
  margin: 0;
}
.prediction-section h3 {
  font-size: 1rem;
}
.prediction-note {
  display: flex;
  gap: 0.55rem;
  align-items: baseline;
  margin: 0;
  padding: 0.65rem 0.8rem;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  background: var(--color-info-soft);
  color: var(--color-info);
  font-size: 0.85rem;
}
.prediction-note svg {
  align-self: flex-start;
  margin-top: 0.15rem;
}
.prediction-budget {
  padding: 0.8rem;
  border: 1px solid var(--color-border);
  border-radius: 6px;
}
.prediction-budget[open] summary {
  margin-bottom: 0.75rem;
}
.prediction-footer {
  justify-content: flex-end;
  border-top: 1px solid var(--color-border);
  padding-top: 0.9rem;
}
@media (max-width: 1140px) {
  .prediction-layout {
    grid-template-columns: minmax(0, 1fr);
  }
  .prediction-inventory.is-sidebar {
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 30rem), 1fr));
  }
}
</style>

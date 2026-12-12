<script setup lang="ts">
import StatusGlyph from './StatusGlyph.vue'
import PodPlacement from './PodPlacement.vue'
import { placementFields } from '../placement'
import { ref, computed, watch, onMounted, onScopeDispose } from 'vue'
import Button from 'primevue/button'
import UiIcon from './UiIcon.vue'
import Message from 'primevue/message'
import InputText from 'primevue/inputtext'
import InputNumber from 'primevue/inputnumber'
import Textarea from 'primevue/textarea'
import Select from 'primevue/select'
import ResourcePicker from './ResourcePicker.vue'
import UtcDateTime from './UtcDateTime.vue'
import ResourceBudget from './ResourceBudget.vue'
import PreparationEventRange from './PreparationEventRange.vue'
import FieldTree from './FieldTree.vue'
import ActivityPanel from './ActivityPanel.vue'
import ResourceHealth from './ResourceHealth.vue'
import { catalog, resourceApi, options, session, errorText } from '../api'
import { field, object, text, array } from '../resources'
import { validName, validateBuildResources } from '../forms'
import { healthSummary } from '../resource-health'
import { coverageRange } from '../utc-time'
import { randomId } from '../random-id'
import type { JsonObject } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = withDefaults(
  defineProps<{
    graphName?: string
    preparationRef?: { namespace: string; name: string; uid: string }
    showActivity?: boolean
  }>(),
  { showActivity: true },
)
const emit = defineEmits<{ created: [resource: Resource] }>()
const name = ref(''),
  graphName = ref(props.graphName || ''),
  from = ref(''),
  through = ref('')
const graph = ref<Resource>(),
  current = ref<Resource>(),
  preview = ref<Resource>()
const existingName = ref(''),
  existing = ref<Resource>()
const error = ref(''),
  busy = ref(false),
  aliasesError = ref(''),
  loadingAliases = ref(false),
  tableJson = ref('{}')
const choices = ref<
  Record<string, { mode: string; name: string; resources: JsonObject; placement?: string }>
>({})
const concurrency = ref(4),
  maxAttempts = ref(3)
const tablePlacement = ref(''),
  graphPlacement = ref('')
const tableResources = ref<JsonObject>({})
const graphResources = ref<JsonObject>({}),
  retryResources = ref<JsonObject>({})
const controller = new AbortController()
let draftRevision = 0
let timer: ReturnType<typeof setTimeout> | undefined
watch(
  () => props.graphName,
  (v) => {
    if (!current.value) graphName.value = v || ''
  },
)
watch(graphName, () => {
  graph.value = undefined
  aliasesError.value = ''
  choices.value = {}
})
watch(
  [
    name,
    graphName,
    from,
    through,
    choices,
    tableJson,
    concurrency,
    maxAttempts,
    tableResources,
    graphResources,
    tablePlacement,
    graphPlacement,
  ],
  () => {
    draftRevision++
    preview.value = undefined
  },
  { deep: true },
)
function selectedGraph(value: Resource | undefined) {
  const previousChoices = graph.value?.uid === value?.uid ? choices.value : {}
  graph.value = value
  if (!value) return
  aliasesError.value = ''
  choices.value = Object.fromEntries(
    Object.keys(object(value.spec?.tables)).map((alias) => [
      alias,
      Object.hasOwn(previousChoices, alias)
        ? previousChoices[alias]
        : { mode: 'Create snapshot', name: '', resources: {} },
    ]),
  )
}
async function loadGraph() {
  const requested = graphName.value
  loadingAliases.value = true
  aliasesError.value = ''
  try {
    const selected = await resourceApi.Graph.get(
      { namespace: session.namespace, name: requested },
      options(controller.signal),
    )
    if (requested === graphName.value && !controller.signal.aborted) selectedGraph(selected)
  } catch (e) {
    if (requested === graphName.value && !controller.signal.aborted)
      aliasesError.value = errorText(e)
  } finally {
    loadingAliases.value = false
  }
}
function intent(): JsonObject {
  validName(name.value)
  validName(graphName.value)
  const coverage = coverageRange(from.value, through.value)
  const tables: JsonObject = graph.value
    ? Object.fromEntries(
        Object.entries(choices.value).map(([alias, choice]) => {
          if (choice.mode === 'Use snapshot') {
            validName(choice.name)
            return [alias, { snapshotRef: { name: choice.name } }]
          }
          return [
            alias,
            {
              ...placementFields('snapshotTable', choice.placement),
              snapshotTemplate: Object.keys(choice.resources).length
                ? { resources: validateBuildResources(choice.resources) }
                : {},
            },
          ]
        }),
      )
    : object(JSON.parse(tableJson.value))
  if (!Object.keys(tables).length)
    throw new Error('Declare an explicit create or reuse choice for every graph table alias.')
  for (const [alias, value] of Object.entries(tables)) {
    const entry = object(value)
    if (Object.hasOwn(entry, 'snapshotRef') === Object.hasOwn(entry, 'snapshotTemplate'))
      throw new Error(`${alias}: choose exactly one snapshotRef or snapshotTemplate.`)
    if (entry.snapshotRef === null || entry.snapshotTemplate === null)
      throw new Error(`${alias}: snapshot choices cannot be null.`)
  }
  const resources = Object.keys(graphResources.value).length
    ? validateBuildResources(graphResources.value)
    : undefined
  return {
    graphRef: { name: graphName.value },
    coverage: {
      ...(coverage.completeFrom ? { completeFrom: coverage.completeFrom } : {}),
      completeThrough: coverage.completeThrough,
    },
    tables,
    execution: {
      ...placementFields('snapshotTable', tablePlacement.value),
      ...placementFields('snapshotGraph', graphPlacement.value, 'graphPlacementTemplateRef'),
      maxConcurrentTableBuilds: concurrency.value,
      retryPolicy: { maxAttempts: maxAttempts.value },
      ...(Object.keys(tableResources.value).length
        ? { tableResources: validateBuildResources(tableResources.value) }
        : {}),
      ...(resources ? { graphResources: resources } : {}),
    },
  }
}
async function act(previewOnly: boolean) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    const req = { namespace: session.namespace, name: name.value, spec: intent() }
    if (previewOnly) {
      const requestedRevision = draftRevision
      const result = await catalog.previewSnapshotPreparation(req, options(controller.signal))
      if (requestedRevision === draftRevision) preview.value = result
    } else {
      current.value = await catalog.createSnapshotPreparation(req, options(controller.signal))
      emit('created', current.value)
      observe()
    }
  } catch (e) {
    error.value = errorText(e)
  } finally {
    busy.value = false
  }
}
async function refresh() {
  const record = current.value
  if (!record) return
  const value = await catalog.getSnapshotPreparation(
    { namespace: record.namespace, name: record.name },
    options(controller.signal),
  )
  if (value.uid !== record.uid)
    throw new Error('Preparation replaced. Open the intended current preparation.')
  current.value = value
}
function refreshReview() {
  detailRefresh.value++
  void refresh().catch((e) => (error.value = errorText(e)))
}
function inspectExisting() {
  current.value = existing.value
  observe()
}
function observe() {
  if (timer) clearTimeout(timer)
  timer = setTimeout(async () => {
    try {
      await refresh()
    } catch (e) {
      if (!controller.signal.aborted) error.value = errorText(e)
    } finally {
      if (!controller.signal.aborted) observe()
    }
  }, 3000)
}
const steps = computed(() => [
  ...Object.entries(object(current.value?.status?.tables)),
  ...(current.value?.status?.graphSnapshot
    ? [['$graph', current.value.status.graphSnapshot] as const]
    : []),
])
const failed = computed(() =>
  steps.value.filter(
    ([, step]) =>
      field(step, 'phase') === 'Failed' &&
      !field(step, 'reused') &&
      field(step, 'lastBuildRef.uid'),
  ),
)
const detailRefresh = ref(0)
const buildFailures = ref<Record<string, NonNullable<ReturnType<typeof healthSummary>['failure']>>>(
  {},
)
watch(
  () =>
    current.value &&
    JSON.stringify([
      current.value.uid,
      detailRefresh.value,
      ...failed.value.map(([alias, step]) => [
        alias,
        field(step, 'lastBuildRef.name'),
        field(step, 'lastBuildRef.uid'),
      ]),
    ]),
  async (_, __, onCleanup) => {
    const request = new AbortController()
    onCleanup(() => request.abort())
    buildFailures.value = {}
    const namespace = current.value?.namespace
    if (!namespace) return
    await Promise.all(
      failed.value.map(async ([alias, step]) => {
        const name = text(field(step, 'lastBuildRef.name'))
        if (!name) return
        try {
          const build = await resourceApi.SnapshotBuild.get(
            { namespace, name },
            options(request.signal),
          )
          if (
            request.signal.aborted ||
            build.uid !== field(step, 'lastBuildRef.uid') ||
            build.status?.phase !== 'Failed'
          )
            return
          const failure = healthSummary(build).failure
          if (failure) buildFailures.value[alias] = failure
        } catch {
          // The preparation's own diagnostic remains available when child reads are denied.
        }
      }),
    )
  },
)
const requestedTables = computed(() => object(current.value?.spec?.tables))
const observedSteps = computed(() => object(current.value?.status?.tables))
const displayedSteps = computed(() => [
  ...[...new Set([...Object.keys(requestedTables.value), ...Object.keys(observedSteps.value)])].map(
    (alias) => ({
      label: alias,
      key: alias,
      state: text(field(observedSteps.value[alias], 'phase')),
      plannedReuse: !!field(requestedTables.value[alias], 'snapshotRef.name'),
      requestedName: text(field(requestedTables.value[alias], 'snapshotRef.name')),
      observed: observedSteps.value[alias],
    }),
  ),
  {
    label: 'Graph snapshot',
    key: '$graph',
    state: text(field(current.value?.status?.graphSnapshot, 'phase')),
    plannedReuse: false,
    requestedName: '',
    observed: current.value?.status?.graphSnapshot,
  },
])
const stepSummary = computed(() => {
  const counts = new Map<string, number>()
  for (const step of displayedSteps.value) {
    const state = step.state || 'Pending'
    counts.set(state, (counts.get(state) || 0) + 1)
  }
  return [...counts].map(([state, count]) => count + ' ' + state.toLowerCase()).join(' · ')
})
const terminal = computed(() => ['Ready', 'Cancelled'].includes(text(current.value?.status?.phase)))
const command = ref<Parameters<typeof catalog.retrySnapshotPreparation>[0]>()
async function retry() {
  const record = current.value
  if (!record || busy.value || terminal.value) return
  busy.value = true
  error.value = ''
  try {
    if (!command.value) {
      for (const [, step] of failed.value) {
        const build = await resourceApi.SnapshotBuild.get(
          { namespace: record.namespace, name: text(field(step, 'lastBuildRef.name')) },
          options(controller.signal),
        )
        if (
          build.uid !== field(step, 'lastBuildRef.uid') ||
          build.status?.phase !== 'Failed' ||
          build.status?.cleanup !== 'Clean' ||
          String(build.status?.observedGeneration) !== String(build.generation) ||
          build.deletionTimestamp
        )
          throw new Error(
            'Retry waits for exact failed build cleanup to be Clean. Refresh before retrying.',
          )
      }
      const overrides: Record<string, JsonObject> = {}
      if (Object.keys(retryResources.value).length) {
        validateBuildResources(retryResources.value)
        for (const [alias] of failed.value) overrides[alias] = retryResources.value
      }
      command.value = {
        namespace: record.namespace,
        name: record.name,
        uid: record.uid,
        resourceVersion: record.resourceVersion,
        commandId: randomId(),
        sequence: BigInt(Number(record.status?.observedCommandSequence || 0) + 1),
        failedBuildRefs: failed.value.map(([, step]) => ({
          name: text(field(step, 'lastBuildRef.name')),
          uid: text(field(step, 'lastBuildRef.uid')),
          ordinal: Number(field(step, 'lastBuildRef.ordinal')),
        })),
        resourceOverrides: overrides,
      }
    }
    current.value = await catalog.retrySnapshotPreparation(
      command.value,
      options(controller.signal),
    )
    command.value = undefined
  } catch (e) {
    error.value = errorText(e)
  } finally {
    busy.value = false
  }
}
async function cancel() {
  const record = current.value
  if (!record || busy.value) return
  busy.value = true
  error.value = ''
  try {
    current.value = await catalog.cancelSnapshotPreparation(
      {
        namespace: record.namespace,
        name: record.name,
        uid: record.uid,
        resourceVersion: record.resourceVersion,
      },
      options(controller.signal),
    )
  } catch (e) {
    error.value = errorText(e)
  } finally {
    busy.value = false
  }
}
onMounted(async () => {
  if (props.preparationRef) {
    try {
      if (props.preparationRef.namespace !== session.namespace)
        throw new Error('Preparation namespace differs from this workspace.')
      const value = await catalog.getSnapshotPreparation(
        { namespace: session.namespace, name: props.preparationRef.name },
        options(controller.signal),
      )
      if (value.uid !== props.preparationRef.uid) throw new Error('Preparation replaced.')
      current.value = value
      observe()
    } catch (e) {
      error.value = errorText(e)
    }
  } else if (graphName.value) await loadGraph()
})
onScopeDispose(() => {
  controller.abort()
  if (timer) clearTimeout(timer)
})
</script>
<template>
  <section class="preparation" aria-label="Training data preparation">
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <template v-if="current">
      <header class="preparation-header">
        <div>
          <h3>{{ current.name }} · {{ current.status?.phase || 'Pending' }}</h3>
          <p aria-label="Preparation step summary">{{ stepSummary }}</p>
        </div>
        <Button
          label="Refresh preparation"
          severity="secondary"
          outlined
          size="small"
          :disabled="busy"
          @click="refreshReview"
        >
          <template #icon><UiIcon name="refresh" :size="16" /></template>
        </Button>
      </header>
      <div class="preparation-layout">
        <div class="preparation-column">
          <section class="preparation-card stack" aria-label="Preparation steps">
            <h4><UiIcon name="cube" /> Preparation steps</h4>
            <ResourceHealth :resource="current" />
            <div class="preparation-scroll" tabindex="0" role="group" aria-label="Build steps">
              <table>
                <thead>
                  <tr>
                    <th scope="col">Step</th>
                    <th scope="col">State</th>
                    <th scope="col">Snapshot</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="step in displayedSteps" :key="step.key">
                    <th scope="row">{{ step.label }}</th>
                    <td>
                      <StatusGlyph :value="step.state || 'Not yet reported'" />
                      <template v-if="step.state === 'Failed'">
                        <strong class="step-diagnostic">{{
                          buildFailures[step.key]?.code || field(step.observed, 'diagnosticCode')
                        }}</strong>
                        <small v-if="buildFailures[step.key]?.message">{{
                          buildFailures[step.key]?.message
                        }}</small>
                        <small v-if="buildFailures[step.key]?.suggestedAction"
                          ><strong>Next step</strong>
                          {{ buildFailures[step.key]?.suggestedAction }}</small
                        >
                      </template>
                      <small v-if="field(step.observed, 'attempt')">
                        Attempt {{ field(step.observed, 'attempt') }}
                      </small>
                    </td>
                    <td>
                      {{
                        field(step.observed, 'snapshotRef.name') ||
                        field(step.observed, 'snapshotName') ||
                        step.requestedName ||
                        'Pending'
                      }}
                      <small v-if="field(step.observed, 'reused')">Reused snapshot</small>
                      <small v-else-if="step.plannedReuse">Requested existing snapshot</small>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>
          <section v-if="failed.length && !terminal" class="preparation-card stack">
            <h4><UiIcon name="refresh" /> Retry failed steps</h4>
            <p>
              Retry preserves completed snapshots and exact frozen inputs. It adds one attempt per
              failed step after cleanup.
            </p>
            <ResourceBudget
              v-model="retryResources"
              label="Failed step retry resources (optional)"
              :disabled="busy || !!command"
            />
            <div class="actions">
              <Button label="Retry failed steps" :disabled="busy" @click="retry" />
            </div>
            <Message v-if="command" severity="info">
              Unconfirmed command retained. Retry resends the same command identity.
            </Message>
          </section>
          <ActivityPanel
            v-if="showActivity"
            :root-ref="{
              namespace: current.namespace,
              kind: 'SnapshotPreparation',
              name: current.name,
              uid: current.uid,
            }"
          />
        </div>
        <aside class="preparation-column">
          <section class="preparation-card stack">
            <h4><UiIcon name="key" /> Preparation identity</h4>
            <dl class="preparation-facts">
              <div>
                <dt>Graph</dt>
                <dd>{{ field(current.spec, 'graphRef.name') || 'Unavailable' }}</dd>
              </div>
              <div>
                <dt>Namespace</dt>
                <dd>{{ current.namespace }}</dd>
              </div>
              <div>
                <dt>UID</dt>
                <dd class="code">{{ current.uid }}</dd>
              </div>
              <div>
                <dt>Complete from (UTC)</dt>
                <dd>{{ field(current.spec, 'coverage.completeFrom') || 'Beginning' }}</dd>
              </div>
              <div>
                <dt>Complete through (UTC)</dt>
                <dd>{{ field(current.spec, 'coverage.completeThrough') || 'Unavailable' }}</dd>
              </div>
            </dl>
          </section>
          <details class="preparation-card">
            <summary>Input provenance, outputs and step diagnostics</summary>
            <FieldTree :value="current.spec" label="Preparation intent" />
            <FieldTree :value="current.status" label="Observed preparation status" />
          </details>
          <div class="preparation-actions actions">
            <Button label="Use preparation for training" @click="emit('created', current)" />
            <Button
              v-if="!terminal"
              label="Cancel preparation"
              severity="danger"
              outlined
              :disabled="busy"
              @click="cancel"
            />
          </div>
        </aside>
      </div>
    </template>
    <p v-else-if="preparationRef && !error" role="status">Loading the selected preparation…</p>
    <template v-else-if="!preparationRef">
      <p class="preparation-intro">
        Declare an immutable preparation. The Operator resolves dependencies and continues the
        builds after you close this view.
      </p>
      <div class="preparation-layout">
        <div class="preparation-column">
          <section class="preparation-card stack">
            <h4><UiIcon name="graph" /> Preparation and graph</h4>
            <div class="preparation-fields">
              <div class="field">
                <label for="preparation-name">Preparation name</label>
                <InputText id="preparation-name" v-model="name" :disabled="busy" />
              </div>
              <ResourcePicker
                id="preparation-graph"
                v-model="graphName"
                kind="Graph"
                label="Graph to prepare"
                :disabled="busy"
                @selected="selectedGraph"
              />
            </div>
            <div class="preparation-fields manual-graph">
              <div class="field">
                <label for="preparation-graph-name">Graph reference name</label>
                <InputText id="preparation-graph-name" v-model="graphName" :disabled="busy" />
                <small
                  >Enter a reference for a graph outside the picker, including a future
                  graph.</small
                >
              </div>
              <Button
                label="Load graph table aliases"
                severity="secondary"
                outlined
                :disabled="busy || !graphName"
                :loading="loadingAliases"
                @click="loadGraph"
              />
            </div>
            <Message v-if="aliasesError" severity="warn">
              {{ aliasesError }} Declare aliases below. The controller validates them when the graph
              becomes available.
            </Message>
          </section>
          <section class="preparation-card stack">
            <h4><UiIcon name="clock" /> Declared coverage</h4>
            <p>
              Coverage declares when source data is complete. The build reads all source rows and
              connectors may capture them at different times.
            </p>
            <PreparationEventRange
              :key="
                JSON.stringify([
                  session.epoch,
                  session.namespace,
                  graphName,
                  graph?.uid,
                  graph?.generation.toString(),
                ])
              "
              :graph="graph"
            />
            <div class="preparation-fields">
              <div class="field">
                <label for="preparation-from">Complete from (optional, UTC)</label>
                <UtcDateTime
                  id="preparation-from"
                  v-model="from"
                  label="Preparation complete from"
                  :disabled="busy"
                />
              </div>
              <div class="field">
                <label for="preparation-through">Complete through (UTC)</label>
                <UtcDateTime
                  id="preparation-through"
                  v-model="through"
                  label="Preparation complete through"
                  required
                  :disabled="busy"
                />
              </div>
            </div>
          </section>
          <section class="preparation-card stack">
            <h4><UiIcon name="data" /> Table snapshots</h4>
            <p>Choose how each graph table alias gets its snapshot.</p>
            <fieldset v-for="(choice, alias) in choices" :key="alias" class="alias-choice">
              <legend>{{ alias }}</legend>
              <div class="preparation-fields">
                <div class="field">
                  <label :for="'preparation-action-' + alias">Snapshot action</label>
                  <Select
                    :input-id="'preparation-action-' + alias"
                    v-model="choice.mode"
                    :options="['Create snapshot', 'Use snapshot']"
                    :disabled="busy"
                    :aria-label="alias + ' snapshot action'"
                  />
                </div>
                <ResourcePicker
                  v-if="choice.mode === 'Use snapshot'"
                  :id="'preparation-reuse-' + alias"
                  v-model="choice.name"
                  kind="TableSnapshot"
                  :label="alias + ' snapshot'"
                  :disabled="busy"
                />
              </div>
              <details v-if="choice.mode !== 'Use snapshot'" class="alias-budget">
                <summary>Initial table build resources (optional)</summary>
                <PodPlacement
                  v-if="choice.mode !== 'Use snapshot'"
                  v-model="choice.placement"
                  role="snapshotTable"
                  :inherited="tablePlacement"
                  :disabled="busy"
                />
                <ResourceBudget
                  v-model="choice.resources"
                  :label="alias + ' build resources'"
                  :disabled="busy"
                />
              </details>
              <div v-if="choice.mode === 'Use snapshot'" class="field">
                <label :for="'preparation-reuse-name-' + alias">Snapshot reference name</label>
                <InputText
                  :id="'preparation-reuse-name-' + alias"
                  v-model="choice.name"
                  :aria-label="alias + ' snapshot reference name'"
                  :disabled="busy"
                />
              </div>
            </fieldset>
            <div v-if="!graph" class="field">
              <label for="preparation-tables">Explicit alias choices (JSON)</label>
              <Textarea
                id="preparation-tables"
                v-model="tableJson"
                class="json"
                rows="6"
                :disabled="busy"
                placeholder='{"users":{"snapshotTemplate":{}},"orders":{"snapshotRef":{"name":"orders-retained"}}}'
              />
              <small
                >Enter exactly one <code>snapshotTemplate</code> or <code>snapshotRef</code> for
                each alias.</small
              >
            </div>
            <p v-else-if="!Object.keys(choices).length">
              No table aliases were found for this graph.
            </p>
          </section>
        </div>
        <aside class="preparation-column">
          <section class="preparation-card stack">
            <h4><UiIcon name="settings" /> Execution</h4>
            <details>
              <summary>Execution defaults</summary>
              <div class="field">
                <label for="preparation-concurrency">Maximum concurrent table builds</label>
                <InputNumber
                  input-id="preparation-concurrency"
                  v-model="concurrency"
                  :min="1"
                  :max="64"
                  :disabled="busy"
                  :use-grouping="false"
                />
              </div>
              <div class="field">
                <label for="preparation-attempts">Automatic attempts per created step</label>
                <InputNumber
                  input-id="preparation-attempts"
                  v-model="maxAttempts"
                  :min="1"
                  :max="32"
                  :disabled="busy"
                  :use-grouping="false"
                />
              </div>
              <p>
                Attempts include the first build. Automatic retries apply to retryable failures in
                builds created by this preparation.
              </p>
              <PodPlacement v-model="tablePlacement" role="snapshotTable" :disabled="busy" />
              <ResourceBudget
                v-model="tableResources"
                label="Default table build resources (optional)"
                :disabled="busy"
              />
            </details>
            <details>
              <summary>Graph build resources (optional)</summary>
              <PodPlacement v-model="graphPlacement" role="snapshotGraph" :disabled="busy" />
              <ResourceBudget
                v-model="graphResources"
                label="Graph build resources"
                :disabled="busy"
              />
            </details>
          </section>
          <details class="preparation-card">
            <summary>Inspect an existing preparation</summary>
            <ResourcePicker
              id="existing-preparation"
              v-model="existingName"
              kind="SnapshotPreparation"
              label="Saved preparations"
              :disabled="busy"
              @selected="existing = $event"
            />
            <Button
              label="Inspect preparation"
              outlined
              :disabled="busy || !existing"
              @click="inspectExisting"
            />
          </details>
          <section
            v-if="preview"
            class="preparation-card stack preparation-preview"
            aria-label="Advisory preview"
          >
            <h4><UiIcon name="book" /> Advisory preview</h4>
            <p v-if="preview.status?.message">{{ preview.status.message }}</p>
            <p v-if="preview.status?.aliasValidation">{{ preview.status.aliasValidation }}</p>
            <dl v-if="array(preview.status?.dependencies).length" class="preparation-facts">
              <div v-for="(dependency, index) in array(preview.status?.dependencies)" :key="index">
                <dt>{{ field(dependency, 'kind') }} · {{ field(dependency, 'name') }}</dt>
                <dd>{{ field(dependency, 'availability') }}</dd>
              </div>
            </dl>
            <details>
              <summary>Preview evidence</summary>
              <FieldTree :value="preview.status" />
            </details>
          </section>
        </aside>
      </div>
      <footer class="preparation-actions actions">
        <Button
          label="Preview (optional)"
          severity="secondary"
          outlined
          :disabled="busy"
          @click="act(true)"
        />
        <Button label="Create preparation" :disabled="busy" @click="act(false)" />
      </footer>
    </template>
  </section>
</template>

<style scoped>
.step-diagnostic {
  display: block;
  overflow-wrap: anywhere;
}
.preparation {
  display: grid;
  gap: 16px;
  width: min(100%, 1200px);
  min-width: 0;
  margin-inline: auto;
  padding-top: 16px;
}
.preparation h3,
.preparation h4,
.preparation p {
  margin: 0;
  overflow-wrap: anywhere;
}
.preparation-header {
  display: flex;
  align-items: start;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 12px;
}
.preparation-header h3 {
  margin-bottom: 5px;
  font-size: 21px;
}
.preparation p,
.preparation small {
  color: var(--color-muted);
  font-size: 13px;
  line-height: 1.5;
}
.preparation-layout,
.preparation-column,
.preparation-fields {
  display: grid;
  align-items: start;
  gap: 14px;
  min-width: 0;
}
.preparation-layout {
  grid-template-columns: minmax(0, 1fr) minmax(245px, 31%);
}
.preparation-fields {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
.preparation-card {
  container-type: inline-size;
  min-width: 0;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface);
  padding: 14px;
}
.preparation-card h4 {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 15px;
}
.preparation-card h4 .ui-icon {
  color: var(--color-primary);
}
.preparation-card.stack {
  gap: 10px;
}
.preparation-card small {
  display: block;
  font-size: 12px;
}
.preparation-card .field {
  min-width: 0;
}
.preparation-card :deep(.p-select),
.preparation-card :deep(.p-inputtext),
.preparation-card :deep(.p-inputnumber),
.preparation-card :deep(.p-textarea) {
  width: 100%;
  min-width: 0;
}
.manual-graph > .p-button {
  justify-self: start;
  margin-top: 22px;
}
.alias-choice {
  min-width: 0;
  margin: 0;
  padding: 10px;
  border: 1px solid var(--color-border);
  border-radius: 6px;
}
.alias-choice legend {
  padding-inline: 4px;
  color: var(--color-primary);
  font-size: 13px;
  font-weight: 600;
  overflow-wrap: anywhere;
  max-width: 100%;
}
.alias-choice > .field {
  margin-top: 8px;
}
.alias-budget {
  margin-top: 8px;
}
.preparation-card summary {
  color: var(--color-primary);
  cursor: pointer;
  font-weight: 600;
  overflow-wrap: anywhere;
}
.preparation-card details[open] > summary,
details.preparation-card[open] > summary {
  margin-bottom: 10px;
}
.preparation-card details[open] > p,
.preparation-card details[open] > .field {
  margin-bottom: 12px;
}
.preparation-actions {
  justify-content: flex-end;
  border-top: 1px solid var(--color-border);
  padding-top: 12px;
}
.preparation-preview {
  border-color: color-mix(in srgb, var(--color-info) 45%, var(--color-border));
}
.preparation-preview h4 .ui-icon {
  color: var(--color-info);
}
.preparation-facts {
  display: grid;
  gap: 9px;
  margin: 0;
  overflow-wrap: anywhere;
}
.preparation-facts dt {
  color: var(--color-muted);
  font-size: 12px;
}
.preparation-facts dd {
  margin: 2px 0 0;
}
.preparation-scroll {
  max-width: 100%;
  overflow: auto;
  border: 1px solid var(--color-border);
  border-radius: 6px;
}
.preparation-scroll table {
  width: 100%;
  border-collapse: collapse;
  font-size: 13px;
}
.preparation-scroll th,
.preparation-scroll td {
  padding: 8px;
  border-bottom: 1px solid var(--color-border);
  text-align: left;
  vertical-align: top;
  overflow-wrap: anywhere;
}
.preparation-scroll thead {
  color: var(--color-muted);
  background: var(--color-background);
}
.preparation-scroll tbody th {
  font-weight: 600;
}
.preparation-scroll tr:last-child td,
.preparation-scroll tbody tr:last-child th {
  border-bottom: 0;
}
@container (max-width: 420px) {
  .preparation-card :deep(.budget-row) {
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
  }
}
@media (max-width: 860px) {
  .preparation-layout {
    grid-template-columns: minmax(0, 1fr);
  }
}
@media (max-width: 600px) {
  .preparation-fields {
    grid-template-columns: minmax(0, 1fr);
  }
  .manual-graph > .p-button {
    margin-top: 0;
  }
  .preparation-card {
    padding: 11px;
  }
}
</style>

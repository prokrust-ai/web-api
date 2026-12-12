<script setup lang="ts">
import { ref, reactive, computed, watch, useId, onScopeDispose } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import ResourcePicker from './ResourcePicker.vue'
import PodPlacement from './PodPlacement.vue'
import { selection } from '../placement'
import ResourceBudget from './ResourceBudget.vue'
import FieldHelp from './FieldHelp.vue'
import ReviewCreate from './ReviewCreate.vue'
import UtcDateTime from './UtcDateTime.vue'
import UiIcon from './UiIcon.vue'
import { fieldHelp } from '../field-help'
import { resourceApi, options } from '../api'
import { coverageRange } from '../utc-time'
import { sameObject } from '../object-draft'
import { ready, field, object, text } from '../resources'
import { validName, timestamp } from '../forms'

const props = defineProps<{
  kind: 'TableSnapshot' | 'GraphSnapshot'
  initialTable?: Resource
  initialCoverage?: JsonObject
  initialName?: string
  footerTarget?: string
}>()
const formId = useId()
const emit = defineEmits<{ saved: [resource: Resource]; failed: [message: string] }>()
const name = ref(props.initialName || '')
const error = ref('')
const review = ref(false)
const spec = ref<JsonObject>({})
const form = reactive({
  table: props.initialTable?.name || '',
  graph: '',
  completeFrom: String(props.initialCoverage?.completeFrom || ''),
  completeThrough: String(props.initialCoverage?.completeThrough || ''),
})
const table = ref<Resource | undefined>(props.initialTable),
  graph = ref<Resource>()
const buildPlacement = ref('')
const reviewedPlacement = ref('')
const buildResources = ref<JsonObject>({
  requests: { cpu: '1', memory: '2Gi' },
  limits: { memory: '2Gi' },
})
const snapshotTableUid = ref(''),
  reviewing = ref(false)
const snapshotController = new AbortController()
onScopeDispose(() => snapshotController.abort())
async function validateSnapshotBeforeCreate(reviewedSpec: JsonObject) {
  if (props.kind !== 'TableSnapshot') return
  const tableName = text(field(reviewedSpec, 'data.tableRef.name'))
  const current = await resourceApi.Table.get(
    { namespace: table.value?.namespace || '', name: tableName },
    options(snapshotController.signal),
  )
  if (
    current.uid !== snapshotTableUid.value ||
    !ready(current) ||
    current.status?.semanticDigest !== field(reviewedSpec, 'data.expectedTableDigest')
  )
    throw new Error(
      'The referenced Table identity or digest changed after review. Keep this snapshot draft, close review, and create a replacement from the current Ready Table. Coverage is retained.',
    )
}
const snapshots = reactive<Record<string, string>>({})
const aliases = computed(() => Object.keys(object(graph.value?.spec?.tables)))
watch(
  () => graph.value?.uid,
  () => {
    for (const alias of Object.keys(snapshots)) delete snapshots[alias]
    for (const alias of aliases.value) snapshots[alias] = ''
  },
)
async function build() {
  if (reviewing.value) return
  reviewing.value = true
  error.value = ''
  try {
    validName(name.value)
    if (props.kind === 'TableSnapshot') {
      if (!ready(table.value) || !table.value?.status?.semanticDigest)
        throw new Error('Select a current ready table with a published definition.')
      timestamp(form.completeThrough, 'Complete through')
      if (form.completeFrom) timestamp(form.completeFrom, 'Complete from')
      const coverage = coverageRange(form.completeFrom, form.completeThrough)
      const selected = table.value
      const current = await resourceApi.Table.get(
        { namespace: selected.namespace, name: selected.name },
        options(snapshotController.signal),
      )
      if (snapshotController.signal.aborted) return
      if (table.value?.uid !== selected.uid)
        throw new Error(
          'Table selection changed while checking its definition. Review the selected Table again; coverage is retained.',
        )
      if (
        current.uid !== selected.uid ||
        !sameObject(current.spec, selected.spec) ||
        current.status?.semanticDigest !== selected.status?.semanticDigest
      ) {
        table.value = current
        throw new Error(
          'The Table definition or digest changed. Coverage is retained. Inspect the current Table, then review the replacement again.',
        )
      }
      const currentDigest = current.status?.semanticDigest
      if (
        !ready(current) ||
        typeof currentDigest !== 'string' ||
        !/^sha256:[0-9a-f]{64}$/.test(currentDigest)
      )
        throw new Error(
          'The current Table is not Ready. Wait for its definition to reconcile before reviewing a snapshot.',
        )
      snapshotTableUid.value = current.uid
      spec.value = {
        data: {
          tableRef: {
            name: current.name,
            uid: current.uid,
            generation: Number(current.generation),
            semanticDigest: currentDigest,
          },
          expectedTableDigest: currentDigest,
          source: { mode: 'ResolveCurrent' },
          coverage,
        },
      }
    } else {
      if (
        !ready(graph.value) ||
        !graph.value?.status?.semanticDigest ||
        !aliases.value.length ||
        aliases.value.some((a) => !snapshots[a])
      )
        throw new Error('Select a ready graph and a snapshot for every table alias.')
      const inputs: JsonObject = {}
      for (const alias of aliases.value) {
        const input = await resourceApi.TableSnapshot.get(
          { namespace: graph.value.namespace, name: snapshots[alias]! },
          options(snapshotController.signal),
        )
        if (
          !ready(input) ||
          !field(input.status, 'publication.artifactDigest') ||
          !input.status?.dataIdentity
        )
          throw new Error(`Table snapshot for ${alias} has no verified publication.`)
        if (
          field(input.spec, 'data.tableRef.name') !==
          field(object(graph.value.spec?.tables)[alias], 'tableRef.name')
        )
          throw new Error(`Table snapshot for ${alias} belongs to another table.`)
        inputs[alias] = {
          name: input.name,
          uid: input.uid,
          artifactDigest: text(field(input.status, 'publication.artifactDigest')),
          dataIdentity: text(input.status.dataIdentity),
        }
      }
      spec.value = {
        data: {
          graphRef: {
            name: graph.value.name,
            uid: graph.value.uid,
            generation: Number(graph.value.generation),
            semanticDigest: text(graph.value.status.semanticDigest),
          },
          expectedGraphDigest: graph.value.status.semanticDigest,
          tableSnapshots: inputs,
          formatVersion: 'prokrust.graph/v2',
          samplerVersion: 'prokrust.sampler/v1',
        },
      }
    }
    reviewedPlacement.value =
      selection(
        props.kind === 'TableSnapshot' ? 'snapshotTable' : 'snapshotGraph',
        buildPlacement.value,
      )?.name || ''
    review.value = true
  } catch (e) {
    error.value = (e as Error).message
    if (!snapshotController.signal.aborted) emit('failed', error.value)
  } finally {
    reviewing.value = false
  }
}
</script>
<template>
  <form :id="formId" class="snapshot-form stack" @submit.prevent="build">
    <div class="snapshot-form-layout">
      <div class="snapshot-form-main">
        <section class="panel snapshot-form-section" aria-label="Snapshot inputs">
          <header class="snapshot-form-heading">
            <UiIcon :name="kind === 'TableSnapshot' ? 'data' : 'graph'" :size="18" />
            <h2>Snapshot inputs</h2>
          </header>
          <div class="form-grid">
            <div class="field">
              <label for="data-name"
                ><span>Name<FieldHelp label="Name" :text="fieldHelp('Name')" /></span
              ></label>
              <InputText
                id="data-name"
                v-model="name"
                aria-label="Name"
                placeholder="Choose a resource name"
                required
              />
            </div>
            <ResourcePicker
              v-if="kind === 'TableSnapshot'"
              id="snapshot-table"
              v-model="form.table"
              kind="Table"
              label="Table to snapshot"
              ready-only
              @selected="table = $event"
            />
            <ResourcePicker
              v-else
              id="snapshot-graph"
              v-model="form.graph"
              kind="Graph"
              label="Graph to snapshot"
              ready-only
              @selected="graph = $event"
            />
          </div>
          <p v-if="kind === 'TableSnapshot'" class="muted">
            The snapshot resolves the current source objects and pins the Ready Table definition.
          </p>
        </section>
        <section
          v-if="kind === 'TableSnapshot'"
          class="panel snapshot-form-section"
          aria-label="Snapshot coverage"
        >
          <header class="snapshot-form-heading">
            <UiIcon name="clock" :size="18" />
            <h2>Coverage</h2>
          </header>
          <div class="form-grid">
            <div class="field">
              <label for="coverage-from">
                <span>
                  Complete from (optional, UTC)<FieldHelp
                    label="Complete from (optional, UTC)"
                    :text="fieldHelp('Complete from (optional, UTC)')"
                  />
                </span>
              </label>
              <UtcDateTime
                id="coverage-from"
                v-model="form.completeFrom"
                label="Complete from (optional, UTC)"
              />
            </div>
            <div class="field">
              <label for="coverage-through">
                <span>
                  Complete through (UTC)<FieldHelp
                    label="Complete through (UTC)"
                    :text="fieldHelp('Complete through (UTC)')"
                  />
                </span>
              </label>
              <UtcDateTime
                id="coverage-through"
                v-model="form.completeThrough"
                label="Complete through (UTC)"
                required
              />
            </div>
          </div>
        </section>
        <section
          v-else-if="aliases.length"
          class="panel snapshot-form-section"
          aria-label="Table snapshots by alias"
        >
          <header class="snapshot-form-heading">
            <UiIcon name="link" :size="18" />
            <h2>Table snapshots by alias</h2>
          </header>
          <p class="muted">Select a Ready Table snapshot for each graph alias.</p>
          <div class="form-grid">
            <ResourcePicker
              v-for="alias in aliases"
              :key="alias"
              :id="'snapshot-' + alias"
              v-model="snapshots[alias]"
              kind="TableSnapshot"
              :label="alias + ' snapshot'"
              ready-only
              :filter="
                (r) =>
                  field(r.spec, 'data.tableRef.name') ===
                  field(object(graph?.spec?.tables)[alias], 'tableRef.name')
              "
            />
          </div>
        </section>
      </div>
      <section class="panel snapshot-form-section" aria-labelledby="snapshot-budget-heading">
        <header class="snapshot-form-heading">
          <UiIcon name="cube" :size="18" />
          <h2 id="snapshot-budget-heading">Build budget</h2>
        </header>
        <PodPlacement
          v-model="buildPlacement"
          :role="props.kind === 'TableSnapshot' ? 'snapshotTable' : 'snapshotGraph'"
        />
        <ResourceBudget v-model="buildResources" label="Snapshot build resources" />
      </section>
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <Teleport :to="footerTarget || 'body'" :disabled="!footerTarget" defer>
      <div class="actions" :class="{ 'editor-actions': !footerTarget }">
        <Button
          type="submit"
          :form="formId"
          label="Review creation →"
          :disabled="reviewing"
          :loading="reviewing"
        />
      </div>
    </Teleport>
    <ReviewCreate
      v-model="review"
      :kind="kind"
      :name="name"
      :spec="spec"
      :validate-before-create="validateSnapshotBeforeCreate"
      :build-resources="buildResources"
      :build-placement="reviewedPlacement"
      @saved="emit('saved', $event)"
      @failed="emit('failed', $event)"
    />
  </form>
</template>

<style scoped>
.snapshot-form-layout {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(340px, 37%);
  align-items: start;
  gap: 14px;
}
.snapshot-form-main,
.snapshot-form-section {
  display: grid;
  gap: 14px;
  min-width: 0;
}
.snapshot-form-section {
  padding: 16px;
}
.snapshot-form-heading {
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--color-primary);
}
.snapshot-form-heading h2 {
  margin: 0;
  color: var(--color-text);
  font-size: 1rem;
}
.snapshot-form-section p {
  margin: 0;
  font-size: 0.875rem;
}
.snapshot-form .editor-actions {
  justify-content: flex-end;
}
@media (max-width: 1050px) {
  .snapshot-form-layout {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>

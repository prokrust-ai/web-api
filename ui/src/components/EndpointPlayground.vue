<script setup lang="ts">
import { computed, nextTick, onMounted, onScopeDispose, ref, shallowRef, watch } from 'vue'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Textarea from 'primevue/textarea'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { errorText, playgroundRpc } from '../api'
import {
  appendEventRow,
  entityAlias,
  eventTemplate,
  observationUtc,
  parseEventRows,
  predictionInput,
  type Description,
  type Predictions,
} from '../playground'
import { useQueryContext } from '../query-context'
import UiIcon from './UiIcon.vue'
import PlaygroundResults from './PlaygroundResults.vue'

const props = defineProps<{ endpoint: Resource }>()
const context = useQueryContext()
const entity = computed(() => entityAlias(context?.query.value?.status?.canonicalPql))
const enabled = ref(false)
const open = ref(false)
const description = shallowRef<Description>()
const entityId = ref('')
const time = ref('')
const compare = ref(false)
const alias = ref('')
const table = computed(() => description.value?.tables.find((t) => t.alias === alias.value))
const multiple = computed(() => (table.value?.maxRows ?? 0) > 1)
const rowLabel = computed(() => (multiple.value ? 'Event rows (JSON)' : 'Event row (JSON)'))
const editor = ref<HTMLDivElement>()
const edited = ref<string>()
const templateRow = computed(() =>
  table.value ? eventTemplate(table.value, time.value, entityId.value, entity.value) : '',
)
const row = computed({
  get: () => edited.value ?? templateRow.value,
  set: (value: string) => (edited.value = value),
})
const rowCount = computed(() =>
  compare.value ? parseEventRows(row.value)?.rows.length : undefined,
)

const editorLines = computed(() => {
  const initial = Math.min(12, Math.max(5, (table.value?.columns?.length ?? 0) + 2))
  return multiple.value ? Math.max(initial, row.value.split('\n', 22).length) : initial
})

async function addRow() {
  row.value = appendEventRow(row.value, templateRow.value)
  await nextTick()
  const input = editor.value?.querySelector('textarea')
  if (input) {
    input.focus()
    const end = input.value.lastIndexOf('}')
    input.setSelectionRange(end, end)
    input.scrollTop = input.scrollHeight
  }
}

const result = shallowRef<Predictions>()
const pending = ref('')
const error = ref('')
const config = new AbortController()
let active: AbortController | undefined

onMounted(async () => {
  try {
    const response = await fetch('/ui/config/playground.json', {
      cache: 'no-store',
      signal: config.signal,
    })
    enabled.value = response.ok && (await response.json()).enabled === true
  } catch {
    /* Older installations do not provide the playground. */
  }
})
onScopeDispose(() => {
  config.abort()
  cancel()
})

watch(alias, () => (edited.value = undefined))
watch([entityId, time, compare, alias, row], () => {
  result.value = undefined
  error.value = ''
})

function cancel() {
  active?.abort()
  pending.value = ''
}

function toggle() {
  open.value = !open.value
  if (!open.value) cancel()
  else if (!description.value) void run()
}

async function run() {
  if (pending.value) return
  result.value = undefined
  error.value = ''
  const request = (active = new AbortController())
  const timeout = AbortSignal.timeout(60000)
  const signal = AbortSignal.any([request.signal, timeout])
  const progress = (message: string) => {
    if (!signal.aborted) pending.value = message
  }
  const { namespace, name, uid, status } = props.endpoint
  const target = { namespace, name, uid, revisionDigest: status?.desiredRevisionDigest }
  try {
    if (!description.value) {
      progress('Loading endpoint inputs…')
      const data = await playgroundRpc<Description>('Describe', target, signal, progress)
      signal.throwIfAborted()
      if (!['INT64', 'BYTES'].includes(data.entityDatatype) || !Array.isArray(data.tables))
        throw new Error('Endpoint input metadata is unavailable.')
      time.value =
        data.temporal && data.completeThroughNs ? observationUtc(data.completeThroughNs) : ''
      alias.value = data.tables[0]?.alias ?? ''
      description.value = data
      return
    }
    const input = predictionInput(
      description.value,
      entityId.value,
      time.value,
      compare.value ? { alias: alias.value, row: row.value } : undefined,
    )
    progress(compare.value ? 'Comparing predictions…' : 'Running prediction…')
    const data = await playgroundRpc<Predictions>(
      'Predict',
      { ...target, ...input },
      signal,
      progress,
    )
    signal.throwIfAborted()
    if (
      !data.baseline?.prediction ||
      !!data.withEvent !== compare.value ||
      (data.withEvent && data.withEvent.prediction?.kind !== data.baseline.prediction.kind)
    )
      throw new Error('The endpoint returned an incomplete prediction.')
    result.value = data
  } catch (cause) {
    if (!request.signal.aborted)
      error.value = timeout.aborted
        ? 'The endpoint took too long to respond. Please retry.'
        : errorText(cause)
  } finally {
    if (!request.signal.aborted) pending.value = ''
  }
}
</script>

<template>
  <section v-if="enabled" class="playground panel" aria-label="Playground">
    <h3>
      <button class="toggle" type="button" :aria-expanded="open" @click="toggle">
        <UiIcon name="play" :size="19" />
        Playground
        <UiIcon :name="open ? 'down' : 'chevron'" :size="18" />
      </button>
    </h3>
    <form v-if="open" autocomplete="off" @submit.prevent="run">
      <template v-if="description">
        <div class="inputs">
          <label class="field">
            <span
              >Entity ID
              <span class="muted">· {{ entity || description.entityDatatype }}</span></span
            >
            <InputText
              v-model="entityId"
              :disabled="!!pending"
              aria-label="Entity ID"
              spellcheck="false"
              :placeholder="
                description.entityDatatype === 'INT64' ? 'Integer graph key' : 'Text graph key'
              "
            />
          </label>
          <label v-if="description.temporal" class="field">
            Observation time (UTC)
            <InputText
              v-model="time"
              :disabled="!!pending"
              aria-label="Observation time (UTC)"
              spellcheck="false"
              placeholder="YYYY-MM-DDTHH:mm:ssZ or Unix ns"
            />
          </label>
        </div>
        <p v-if="description.temporal" class="muted">
          Use UTC with seconds and up to 9 fractional digits, or Unix nanoseconds.
          <template v-if="description.completeThroughNs"
            >Snapshot through {{ observationUtc(description.completeThroughNs) }}.</template
          >
        </p>
        <label v-if="description.tables.length" class="compare">
          <input type="checkbox" v-model="compare" :disabled="!!pending" />
          {{ multiple ? 'Compare with events' : 'Compare with an event' }}
        </label>
        <div v-if="compare && table" class="event">
          <div>
            <label class="field"
              >Event table
              <select v-model="alias" :disabled="!!pending" aria-label="Event table">
                <option v-for="item in description.tables" :key="item.alias" :value="item.alias">
                  {{ item.alias }}
                </option>
              </select>
            </label>
            <p>
              <template v-if="multiple">
                Paste one JSON object or an array of up to {{ table.maxRows }} rows. Give each row a
                unique key. All rows apply together to this comparison only.
              </template>
              <template v-else
                >Compare both predictions at the same time. The new row applies only to this
                request.</template
              >
            </p>
            <p class="muted">
              Quote Unix nanoseconds and large integer keys. Leave decimal numbers, booleans and
              <code>null</code> for absent links unquoted.
            </p>
            <p v-if="edited !== undefined" class="muted">
              If you change the entity or time, update the event data too. Resetting restores one
              template row.
            </p>
          </div>
          <div ref="editor" class="field">
            <div class="actions between">
              <strong>{{ rowLabel }}</strong>
              <div class="actions">
                <Button
                  v-if="multiple"
                  type="button"
                  label="Add row"
                  size="small"
                  outlined
                  :disabled="!!pending || rowCount === undefined || rowCount >= table.maxRows"
                  @click="addRow"
                />
                <Button
                  type="button"
                  :label="multiple ? 'Reset rows' : 'Reset row'"
                  size="small"
                  text
                  :disabled="!!pending || edited === undefined"
                  @click="edited = undefined"
                />
              </div>
            </div>
            <Textarea
              v-model="row"
              :aria-label="rowLabel"
              :disabled="!!pending"
              :rows="editorLines"
              spellcheck="false"
            />
            <small v-if="multiple" class="muted" aria-live="polite">
              {{
                rowCount === undefined
                  ? 'Check the JSON syntax.'
                  : rowCount + ' of ' + table.maxRows + ' rows'
              }}
            </small>
          </div>
        </div>
      </template>
      <p v-if="error" role="alert">{{ error }}</p>
      <div class="actions">
        <template v-if="pending">
          <Button label="Cancel" type="button" severity="secondary" outlined @click="cancel" />
          <span class="muted" role="status">{{ pending }}</span>
        </template>
        <Button
          v-else
          type="submit"
          :label="
            !description
              ? 'Retry loading inputs'
              : compare
                ? 'Compare predictions'
                : 'Run prediction'
          "
        >
          <template #icon><UiIcon :name="description ? 'play' : 'refresh'" /></template>
        </Button>
      </div>
      <PlaygroundResults v-if="result" :result="result" :event-count="rowCount" />
    </form>
  </section>
</template>

<style scoped>
.playground {
  container-type: inline-size;
  overflow-wrap: anywhere;
  font-size: 13px;
}
h3,
p {
  margin: 0;
}
.toggle {
  display: flex;
  align-items: center;
  width: 100%;
  gap: 0.6rem;
  border: 0;
  padding: 0;
  color: inherit;
  background: none;
  font-weight: 650;
  cursor: pointer;
}
.toggle svg:first-child {
  color: var(--color-primary);
}
.toggle svg:last-child {
  margin-inline-start: auto;
}
form,
.inputs,
.event {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1rem;
}
form {
  margin-top: 1.25rem;
}
.inputs + p {
  margin-top: -0.5rem;
  font-size: 12px;
}
.compare {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  cursor: pointer;
  width: fit-content;
}
.compare input {
  accent-color: var(--color-primary);
  width: 16px;
  height: 16px;
  margin: 0;
}
.event {
  border-block: 1px solid var(--color-border);
  padding-block: 1rem;
}
.event p {
  margin-top: 0.75rem;
}
.event select,
.event textarea {
  width: 100%;
  background: var(--color-background);
  color: var(--color-text);
  border: 1px solid var(--color-border);
  border-radius: 6px;
  padding: 0.7rem;
}
.event select {
  font: inherit;
}
.event textarea {
  resize: vertical;
  font:
    13px/1.5 ui-monospace,
    monospace;
}
[role='alert'] {
  color: var(--color-danger);
  background: var(--color-danger-soft);
  padding: 0.8rem;
  border-radius: 6px;
}
@container (min-width: 540px) {
  .inputs:has(> :nth-child(2)),
  .event {
    grid-template-columns: minmax(0, 2fr) minmax(0, 3fr);
  }
  .event {
    gap: 1.5rem;
  }
}
</style>

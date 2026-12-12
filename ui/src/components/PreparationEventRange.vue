<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import Button from 'primevue/button'
import Select from 'primevue/select'
import Message from 'primevue/message'
import { errorText, options, resourceApi, session } from '../api'
import { field, object, text } from '../resources'
import TableProfiler from './TableProfiler.vue'

const props = defineProps<{ graph?: Resource }>()
const tables = computed(() =>
  Object.entries(
    object(props.graph?.namespace === session.namespace ? props.graph?.spec?.tables : undefined),
  ).flatMap(([alias, value]) => {
    const name = text(field(value, 'tableRef.name'))
    return name ? [{ label: alias === name ? alias : alias + ' · ' + name, name, alias }] : []
  }),
)
const expanded = ref(false)
const alias = ref('')
const table = ref<Resource>()
const error = ref('')
const loading = ref(false)
const attempt = ref(0)
const selected = computed(() => tables.value.find((entry) => entry.alias === alias.value))
function toggle() {
  expanded.value = !expanded.value
  if (expanded.value && !alias.value && tables.value.length === 1)
    alias.value = tables.value[0]!.alias
}
watch([expanded, selected, attempt], async ([shown, entry], _, onCleanup) => {
  table.value = undefined
  error.value = ''
  loading.value = false
  if (!shown || !entry) return
  const request = new AbortController()
  onCleanup(() => request.abort())
  loading.value = true
  try {
    const resource = await resourceApi.Table.get(
      { namespace: session.namespace, name: entry.name },
      options(request.signal),
    )
    if (!request.signal.aborted) table.value = resource
  } catch (cause) {
    if (!request.signal.aborted) error.value = errorText(cause)
  } finally {
    if (!request.signal.aborted) loading.value = false
  }
})
</script>
<template>
  <div class="stack">
    <div class="actions">
      <Button
        label="Scan event range"
        outlined
        :aria-expanded="expanded"
        :disabled="!tables.length"
        @click="toggle"
      />
      <span class="muted">Scanning source rows can take time.</span>
    </div>
    <p v-if="!tables.length">Select a graph with a table to scan its event range.</p>
    <section v-if="expanded" class="stack" aria-label="Scan graph table event range">
      <p>
        The observed range describes the rows read from this table. Declared coverage stays as
        entered.
      </p>
      <label class="field">
        <span>Graph table to scan</span>
        <Select
          v-model="alias"
          aria-label="Graph table to scan"
          placeholder="Select a graph table"
          :options="tables"
          option-label="label"
          option-value="alias"
        />
      </label>
      <p v-if="loading" role="status">Loading table definition…</p>
      <Message v-if="error" severity="error" role="alert"
        >{{ error }} <Button label="Retry loading table" text @click="attempt++"
      /></Message>
      <template v-if="table">
        <TableProfiler
          v-if="table.spec?.featureTimePolicy !== 'Static' && table.spec?.eventTime"
          :key="table.uid"
          :table="table"
          event-range-only
        />
        <p v-else role="status">{{ selected?.name }} has no event-time column to scan.</p>
      </template>
    </section>
  </div>
</template>

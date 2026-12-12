<script setup lang="ts">
import { computed, onScopeDispose, ref, useId } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import TableSpecEditor from './TableSpecEditor.vue'
import FieldTree from './FieldTree.vue'
import DatasetImport from './DatasetImport.vue'
import type { DatasetImportSource } from '../dataset-import'
import UiIcon from './UiIcon.vue'
import { catalog, errorText, options, session } from '../api'
import { tableDefinitionIssues } from '../table-definition'

const emit = defineEmits<{ saved: [value: Resource]; imported: []; busy: [value: boolean] }>()
const dataset = ref<DatasetImportSource>()
const formId = useId()
const name = ref('')
const spec = ref<JsonObject>({
  source: {},
  columns: [],
  primaryKey: '',
  featureTimePolicy: 'Static',
})
const review = ref(false)
const busy = ref(false)
const error = ref('')
const issues = computed(() => tableDefinitionIssues(spec.value))
const lifetime = new AbortController()
async function save() {
  if (!name.value || issues.value.length || busy.value) return
  busy.value = true
  error.value = ''
  try {
    const result = await catalog.createTable(
      { namespace: session.namespace, name: name.value, spec: spec.value },
      options(lifetime.signal),
    )
    if (!lifetime.signal.aborted) emit('saved', result)
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = errorText(e)
  } finally {
    busy.value = false
  }
}
onScopeDispose(() => lifetime.abort())
</script>

<template>
  <DatasetImport
    v-if="dataset"
    :source="dataset"
    @back="dataset = undefined"
    @done="emit('imported')"
    @busy="emit('busy', $event)"
  />
  <form
    v-show="!dataset"
    :id="formId"
    class="stack external-table-form"
    @submit.prevent="review ? save() : (review = true)"
  >
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <template v-if="!review">
      <section class="panel external-table-section" aria-labelledby="table-identity-heading">
        <h2 id="table-identity-heading"><UiIcon name="data" /> Table identity</h2>
        <label class="field">
          <span>Table name</span>
          <InputText v-model.trim="name" required />
        </label>
      </section>
      <TableSpecEditor v-model="spec" allow-dataset-import @import-dataset="dataset = $event" />
      <section
        v-if="issues.length"
        class="external-table-validation"
        aria-labelledby="table-validation-heading"
      >
        <h2 id="table-validation-heading"><UiIcon name="warning" /> Before review</h2>
        <ul>
          <li v-for="issue in issues" :key="issue">{{ issue }}</li>
        </ul>
      </section>
    </template>
    <section v-else class="panel external-table-section" aria-label="Table creation review">
      <h2><UiIcon name="check" /> Review Table {{ name }}</h2>
      <FieldTree :value="spec" label="Reviewed Table definition" />
    </section>
    <footer class="actions table-actions">
      <Button
        v-if="!review"
        type="submit"
        :form="formId"
        label="Review Table"
        :disabled="!name || !!issues.length"
      >
        <template #icon><UiIcon name="arrow" /></template>
      </Button>
      <template v-else>
        <Button
          label="Back to editor"
          text
          severity="secondary"
          :disabled="busy"
          @click="review = false"
        >
          <template #icon><UiIcon name="back" /></template>
        </Button>
        <Button type="submit" :form="formId" label="Create Table" :loading="busy" />
      </template>
    </footer>
  </form>
</template>

<style scoped>
.external-table-form {
  gap: 14px;
}
.external-table-section {
  display: grid;
  gap: 14px;
  padding: 16px;
}
.external-table-section .field {
  width: min(100%, 440px);
}
.external-table-section h2,
.external-table-validation h2 {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0;
  color: var(--color-text);
  font-size: 1rem;
  overflow-wrap: anywhere;
}
.external-table-section h2 > .ui-icon {
  color: var(--color-primary);
}
.external-table-validation {
  display: grid;
  gap: 8px;
  background: var(--color-warning-soft);
  border-radius: 8px;
  padding: 12px 16px;
  color: var(--color-warning);
}
.external-table-validation ul {
  margin: 0;
  padding-inline-start: 20px;
}
.external-table-form .table-actions {
  padding-top: 14px;
  border-top: 1px solid var(--color-border);
  justify-content: flex-end;
}
</style>

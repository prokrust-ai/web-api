<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Textarea from 'primevue/textarea'
import Message from 'primevue/message'
import StructuredFields from './StructuredFields.vue'
import type { JsonObject } from '@bufbuild/protobuf'
import type { Schema } from '../config-schemas'
import { parseObject, simpleForm } from '../connectors'

const props = defineProps<{
  modelValue: JsonObject | null
  schema: Schema
  label: string
  disabled?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: JsonObject | null] }>()
const structured = computed(() => simpleForm(props.schema))
const raw = ref(JSON.stringify(props.modelValue || {}, null, 2))
const error = ref('')
let own = props.modelValue
watch(
  () => props.modelValue,
  (value) => {
    if (value !== own) {
      raw.value = JSON.stringify(value || {}, null, 2)
      error.value = ''
    }
  },
)
function edit(value: string) {
  raw.value = value
  try {
    own = parseObject(value)
    error.value = ''
  } catch (e) {
    own = null
    error.value = e instanceof Error ? e.message : 'Invalid JSON'
  }
  emit('update:modelValue', own)
}
</script>

<template>
  <StructuredFields
    v-if="structured"
    :model-value="modelValue || {}"
    :schema="schema"
    :label="label"
    :disabled="disabled"
    @update:model-value="emit('update:modelValue', $event)"
  />
  <div v-else class="stack">
    <label class="field">
      <span>{{ label }} (JSON)</span>
      <Textarea
        :model-value="raw"
        :aria-label="label"
        :disabled="disabled"
        auto-resize
        rows="5"
        @update:model-value="edit($event || '')"
      />
    </label>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <details>
      <summary>Provider schema</summary>
      <pre>{{ JSON.stringify(schema, null, 2) }}</pre>
    </details>
  </div>
</template>

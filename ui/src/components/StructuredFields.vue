<script setup lang="ts">
import type { JsonObject } from '@bufbuild/protobuf'
import { computed } from 'vue'
import StructuredField from './StructuredField.vue'
import { fieldLabel, inferredSchema, type Schema } from '../config-schemas'
const props = defineProps<{
  modelValue: JsonObject
  schema: Schema
  label?: string
  pathPrefix?: string
  disabled?: boolean
  readOnly?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: JsonObject] }>()
const names = computed(() => [
  ...new Set([
    ...Object.keys(props.schema.properties || {}),
    ...Object.keys(props.modelValue || {}),
  ]),
])
function update(key: string, value: unknown) {
  const next = { ...props.modelValue }
  if (value === undefined) delete next[key]
  else next[key] = value as JsonObject[string]
  emit('update:modelValue', next)
}
</script>
<template>
  <div class="structured-fields" :aria-label="label">
    <StructuredField
      v-for="key in names"
      :key="key"
      :model-value="modelValue[key]"
      :schema="schema.properties?.[key] || inferredSchema(modelValue[key])"
      :label="fieldLabel(key)"
      :path="pathPrefix ? pathPrefix + ' ' + fieldLabel(key) : fieldLabel(key)"
      :required="schema.required?.includes(key)"
      :disabled="disabled"
      :read-only="readOnly"
      @update:model-value="update(key, $event)"
    />
  </div>
</template>
<style scoped>
.structured-fields {
  display: grid;
  gap: 1rem;
  min-width: 0;
}
</style>

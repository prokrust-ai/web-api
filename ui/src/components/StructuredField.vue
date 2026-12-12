<script setup lang="ts">
import { computed, ref } from 'vue'
import InputText from 'primevue/inputtext'
import InputNumber from 'primevue/inputnumber'
import Select from 'primevue/select'
import Button from 'primevue/button'
import FieldHelp from './FieldHelp.vue'
import ResourceBudget from './ResourceBudget.vue'
import { fieldLabel, emptyValue, inferredSchema, type Schema } from '../config-schemas'
import { displayValue } from '../object-draft'
defineOptions({ name: 'StructuredField' })
const props = defineProps<{
  modelValue: unknown
  schema: Schema
  label: string
  path: string
  required?: boolean
  disabled?: boolean
  readOnly?: boolean
  hideLabel?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: unknown] }>()
const mapKey = ref(''),
  mapError = ref('')
const present = computed(() => props.modelValue !== undefined && props.modelValue !== null)
const shape = computed(() => props.schema.type || inferredSchema(props.modelValue).type)
const obj = computed(() =>
  props.modelValue && typeof props.modelValue === 'object' && !Array.isArray(props.modelValue)
    ? (props.modelValue as Record<string, unknown>)
    : {},
)
const list = computed(() => (Array.isArray(props.modelValue) ? props.modelValue : []))
const names = computed(() => [
  ...new Set([...Object.keys(props.schema.properties || {}), ...Object.keys(obj.value)]),
])
const help = computed(
  () =>
    props.schema.description ||
    `${props.label}.${props.required ? ' Required setting.' : ' Optional; leave unset to preserve the server default.'}`,
)
const mapSchema = computed(() =>
  typeof props.schema.additionalProperties === 'object'
    ? props.schema.additionalProperties
    : ({ type: 'string' } as Schema),
)
function set(key: string, value: unknown) {
  const next = { ...obj.value }
  if (value === undefined) delete next[key]
  else next[key] = value
  emit('update:modelValue', next)
}
function item(index: number, value: unknown) {
  const next = [...list.value]
  next[index] = value
  emit('update:modelValue', next)
}
function addMap() {
  const key = mapKey.value.trim()
  if (!key || Object.hasOwn(obj.value, key)) {
    mapError.value = 'Enter a unique setting name.'
    return
  }
  set(key, emptyValue(mapSchema.value))
  mapKey.value = ''
  mapError.value = ''
}
</script>
<template>
  <section class="structured-field" :aria-label="path">
    <div v-if="!required" class="optional-line">
      <label class="field-toggle"
        ><input
          type="checkbox"
          :aria-label="'Set ' + path"
          :checked="present"
          :disabled="disabled || readOnly"
          @change="
            emit(
              'update:modelValue',
              ($event.target as HTMLInputElement).checked ? emptyValue(schema) : undefined,
            )
          "
        /><span>{{ label }}</span></label
      ><FieldHelp :label="path" :text="help" />
    </div>
    <template v-if="present || required">
      <ResourceBudget
        v-if="shape === 'object' && schema.properties?.requests && schema.properties?.limits"
        :model-value="obj as any"
        :label="path"
        :disabled="disabled"
        :read-only="readOnly"
        @update:model-value="emit('update:modelValue', $event)"
      />
      <details v-else-if="shape === 'object'" class="object-fields" :open="!present || undefined">
        <summary>
          {{ required ? label : 'Edit ' + label }}<span v-if="readOnly"> · Read only</span>
        </summary>
        <div class="nested-fields">
          <div v-for="key in names" :key="key">
            <StructuredField
              :model-value="obj[key]"
              :schema="schema.properties?.[key] || inferredSchema(obj[key])"
              :label="fieldLabel(key)"
              :path="path + ' ' + fieldLabel(key)"
              :required="schema.required?.includes(key) || !(key in (schema.properties || {}))"
              :disabled="disabled"
              :read-only="readOnly"
              @update:model-value="set(key, $event)"
            /><Button
              v-if="schema.additionalProperties && !readOnly && !(key in (schema.properties || {}))"
              :label="'Remove ' + path + ' entry ' + key"
              text
              :disabled="disabled"
              @click="set(key, undefined)"
            />
          </div>
          <template v-if="schema.additionalProperties && !readOnly">
            <label class="field"
              ><span>New {{ label }} entry</span
              ><InputText
                v-model="mapKey"
                :aria-label="path + ' new entry name'"
                :disabled="disabled" /></label
            ><Button :label="'Add ' + label + ' entry'" :disabled="disabled" @click="addMap" />
            <p v-if="mapError" role="alert">{{ mapError }}</p>
          </template>
        </div>
      </details>
      <div v-else-if="shape === 'array'" class="array-fields">
        <p v-if="required">{{ label }}<FieldHelp :label="path" :text="help" /></p>
        <p v-if="!list.length" class="muted">No entries.</p>
        <div v-for="(entry, index) in list" :key="index" class="array-entry">
          <StructuredField
            :model-value="entry"
            :schema="schema.items || inferredSchema(entry)"
            :label="label + ' ' + (index + 1)"
            :path="path + ' ' + (index + 1)"
            required
            :disabled="disabled"
            :read-only="readOnly"
            @update:model-value="item(index, $event)"
          />
          <Button
            v-if="!readOnly"
            :label="'Remove ' + label + ' ' + (index + 1)"
            text
            severity="secondary"
            :disabled="disabled"
            @click="
              emit(
                'update:modelValue',
                list.filter((_, i) => i !== index),
              )
            "
          />
        </div>
        <Button
          v-if="!readOnly"
          :label="'Add ' + label + ' entry'"
          outlined
          :disabled="disabled"
          @click="
            emit('update:modelValue', [...list, emptyValue(schema.items || { type: 'string' })])
          "
        />
      </div>
      <div v-else-if="shape === 'boolean' && !schema.enum && !readOnly" class="boolean-line">
        <label class="field-toggle">
          <input
            type="checkbox"
            :checked="modelValue === true"
            :aria-label="path"
            :disabled="disabled"
            @change="emit('update:modelValue', ($event.target as HTMLInputElement).checked)"
          />
          <span v-if="!hideLabel">{{ label }}</span>
        </label>
        <FieldHelp v-if="!hideLabel" :label="path" :text="help" />
      </div>
      <label v-else class="field">
        <span v-if="!hideLabel">{{ label }}<FieldHelp :label="path" :text="help" /></span>
        <span v-if="readOnly" class="read-value">{{ displayValue(modelValue) }}</span>
        <Select
          v-else-if="schema.enum"
          :model-value="modelValue"
          :options="schema.enum"
          :aria-label="path"
          :disabled="disabled"
          @update:model-value="emit('update:modelValue', $event)"
        />
        <InputNumber
          v-else-if="shape === 'number' || shape === 'integer'"
          :model-value="typeof modelValue === 'number' ? modelValue : null"
          :aria-label="path"
          :min="schema.minimum"
          :max="schema.maximum"
          :use-grouping="false"
          :max-fraction-digits="shape === 'integer' ? 0 : 12"
          :disabled="disabled"
          @update:model-value="emit('update:modelValue', $event ?? undefined)"
        />
        <InputText
          v-else
          :model-value="typeof modelValue === 'string' ? modelValue : ''"
          :aria-label="path"
          :disabled="disabled"
          @update:model-value="emit('update:modelValue', $event)"
        />
      </label>
    </template>
  </section>
</template>
<style scoped>
.structured-field {
  min-width: 0;
  overflow-wrap: anywhere;
}
.boolean-line,
.optional-line,
.field-toggle {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.optional-line {
  margin-bottom: 0.4rem;
}
.nested-fields,
.array-fields {
  display: grid;
  gap: 0.8rem;
}
.nested-fields {
  padding: 1rem 0 0 1rem;
  border-left: 2px solid var(--p-content-border-color);
}
.array-entry {
  padding: 0.6rem;
  border: 1px solid var(--p-content-border-color);
  border-radius: 6px;
}
.object-fields summary {
  cursor: pointer;
  font-weight: 600;
}
.read-value {
  padding: 0.5rem;
  background: var(--p-content-background);
  white-space: pre-wrap;
}
</style>

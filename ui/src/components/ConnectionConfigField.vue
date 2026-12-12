<script setup lang="ts">
import { computed, inject, onUnmounted, ref, watch } from 'vue'
import Button from 'primevue/button'
import Select from 'primevue/select'
import InputText from 'primevue/inputtext'
import StructuredField from './StructuredField.vue'
import UiIcon from './UiIcon.vue'
import { emptyValue, fieldLabel, type Schema } from '../config-schemas'
import {
  connectionControl,
  invalidConnectionFields,
  selectedVariant,
  selectVariant,
} from '../connection-form'
import { parseJson, parseObject } from '../forms'

const props = defineProps<{
  schema: Schema
  modelValue: unknown
  path: string
  label: string
  required?: boolean
  disabled?: boolean
  root?: boolean
  arrayItem?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: unknown] }>()
const control = computed(() => connectionControl(props.schema))
const choice = computed(() => (control.value.kind === 'object' ? control.value.choice : undefined))
const data = computed<Record<string, unknown>>(() =>
  props.modelValue && typeof props.modelValue === 'object' && !Array.isArray(props.modelValue)
    ? (props.modelValue as Record<string, unknown>)
    : {},
)
const list = computed<unknown[]>(() => (Array.isArray(props.modelValue) ? props.modelValue : []))
// Keep each array editor's draft attached to its item when a preceding item is removed.
const itemKeys = ref<number[]>([])
let nextKey = 0
watch(
  () => list.value.length,
  (length) => {
    while (itemKeys.value.length < length) itemKeys.value.push(nextKey++)
    itemKeys.value.length = length
  },
  { immediate: true },
)
function removeItem(index: number) {
  itemKeys.value.splice(index, 1)
  emit(
    'update:modelValue',
    list.value.filter((_, i) => i !== index),
  )
}
const variant = computed(() => selectedVariant(choice.value, data.value))
const properties = computed(() => props.schema.properties || {})
const fields = computed(() => {
  const conditional = choice.value?.variants.flatMap((v) => [...v.required, ...v.forbidden]) || []
  return [...new Set([...Object.keys(properties.value), ...Object.keys(data.value)])].filter(
    (k) =>
      k !== choice.value?.field &&
      !variant.value?.forbidden.includes(k) &&
      (variant.value ||
        !conditional.includes(k) ||
        props.schema.required?.includes(k) ||
        Object.hasOwn(data.value, k)),
  )
})
const present = computed(() => props.modelValue !== undefined)
const newKey = ref('')
const keyError = ref('')
const jsonError = ref('')
const jsonInput = ref<HTMLTextAreaElement>()
const raw = ref('')
const errors = inject(invalidConnectionFields)!
const fieldId = Symbol()
function setError(message: string) {
  jsonError.value = message
  if (message) errors.add(fieldId)
  else errors.delete(fieldId)
  jsonInput.value?.setCustomValidity(message)
}
onUnmounted(() => errors.delete(fieldId))
watch(
  () => props.modelValue,
  (value) => {
    if (control.value.kind !== 'json') return
    // Keep the user's formatting after the parent accepts a valid change.
    try {
      if (JSON.stringify(parseJson(raw.value)) === JSON.stringify(value)) return
    } catch {
      /* new external value */
    }
    raw.value = JSON.stringify(value === undefined ? (props.root ? {} : null) : value, null, 2)
    setError('')
  },
  { immediate: true },
)

function editJson(event: Event) {
  const input = event.target as HTMLTextAreaElement
  raw.value = input.value
  try {
    const value = (props.root ? parseObject : parseJson)(raw.value)
    setError('')
    emit('update:modelValue', value)
  } catch (err) {
    setError(err instanceof Error ? err.message : 'Invalid JSON')
  }
}
function set(key: string, value: unknown) {
  const next = { ...data.value, [key]: value }
  if (value === undefined) delete next[key]
  emit('update:modelValue', next)
}
function childSchema(key: string): Schema {
  if (Object.hasOwn(properties.value, key)) return properties.value[key]!
  return typeof props.schema.additionalProperties === 'object'
    ? props.schema.additionalProperties
    : {}
}
function childLabel(key: string) {
  return childSchema(key)?.title || fieldLabel(key)
}
function addKey() {
  const key = newKey.value.trim()
  if (!key || Object.hasOwn(properties.value, key) || Object.hasOwn(data.value, key)) {
    keyError.value = 'Enter a unique property name.'
    return
  }
  set(key, emptyValue(childSchema(key)))
  newKey.value = ''
  keyError.value = ''
}
function item(index: number, value: unknown) {
  const next = [...list.value]
  next[index] = value
  emit('update:modelValue', next)
}
</script>
<template>
  <StructuredField
    v-if="control.kind === 'scalar'"
    v-bind="{ modelValue, schema, path, label, required, disabled }"
    :hide-label="arrayItem"
    @update:model-value="emit('update:modelValue', $event)"
  />
  <section v-else class="connection-field stack" :aria-label="path">
    <label v-if="!required && !root" class="field-toggle">
      <input
        type="checkbox"
        :aria-label="'Set ' + path"
        :checked="present"
        :disabled="disabled"
        @change="
          emit(
            'update:modelValue',
            ($event.target as HTMLInputElement).checked ? emptyValue(schema) : undefined,
          )
        "
      />
      {{ label }}
    </label>
    <template v-if="required || present || root">
      <template v-if="control.kind === 'object'">
        <strong v-if="!root && required && !arrayItem">{{ label }}</strong>
        <p v-if="schema.description" class="muted">{{ schema.description }}</p>
        <label v-if="choice" class="field"
          ><span>{{ choice.label }}</span>
          <Select
            :model-value="variant?.value"
            :options="choice.variants"
            option-label="label"
            option-value="value"
            :aria-label="root ? choice.label : path + ' ' + choice.label"
            :disabled="disabled"
            placeholder="Select an option"
            required
            @update:model-value="
              emit('update:modelValue', selectVariant(schema, choice, data, $event))
            "
          />
        </label>
        <div v-for="key in fields" :key="key" class="stack">
          <ConnectionConfigField
            :schema="childSchema(key)"
            :path="root ? childLabel(key) : path + ' ' + childLabel(key)"
            :label="childLabel(key)"
            :model-value="Object.hasOwn(data, key) ? data[key] : undefined"
            :disabled="disabled"
            :required="
              schema.required?.includes(key) ||
              variant?.required.includes(key) ||
              !Object.hasOwn(properties, key)
            "
            @update:model-value="set(key, $event)"
          />
          <Button
            v-if="!Object.hasOwn(properties, key)"
            :label="'Remove ' + key"
            text
            :disabled="disabled"
            @click="set(key, undefined)"
          />
        </div>
        <template v-if="schema.additionalProperties !== false">
          <label class="field"
            ><span>Additional property name</span
            ><InputText
              v-model="newKey"
              :aria-label="path + ' new property name'"
              :disabled="disabled"
          /></label>
          <Button label="Add property" outlined :disabled="disabled" @click="addKey" />
          <small v-if="keyError" role="alert">{{ keyError }}</small>
        </template>
      </template>
      <template v-else-if="control.kind === 'array'">
        <div class="array-toolbar">
          <strong v-if="required && !arrayItem">{{ label }}</strong>
          <Button
            type="button"
            class="array-action"
            severity="secondary"
            outlined
            :aria-label="'Add ' + label + ' entry'"
            :title="'Add ' + label + ' entry'"
            :disabled="
              disabled || (typeof schema.maxItems === 'number' && list.length >= schema.maxItems)
            "
            @click="emit('update:modelValue', [...list, emptyValue(schema.items!)])"
            ><template #icon><UiIcon name="plus" /></template
          ></Button>
        </div>
        <p v-if="schema.description" class="muted">{{ schema.description }}</p>
        <div v-for="(entry, i) in list" :key="itemKeys[i]" class="connection-array-row">
          <ConnectionConfigField
            array-item
            required
            :model-value="entry"
            :schema="schema.items!"
            :label="label + ' ' + (i + 1)"
            :path="path + ' ' + (i + 1)"
            :disabled="disabled"
            @update:model-value="item(i, $event)"
          />
          <Button
            type="button"
            class="array-action"
            severity="secondary"
            text
            :aria-label="'Remove ' + label + ' ' + (i + 1)"
            title="Remove entry"
            :disabled="disabled"
            @click="removeItem(i)"
            ><template #icon><UiIcon name="trash" /></template
          ></Button>
        </div>
      </template>
      <template v-else>
        <label class="field"
          ><span v-if="!arrayItem">{{ label }} (JSON)</span>
          <textarea
            ref="jsonInput"
            class="p-textarea"
            :aria-label="path"
            :aria-invalid="!!jsonError"
            rows="4"
            :value="raw"
            :disabled="disabled"
            @input="editJson"
          />
        </label>
        <small v-if="jsonError" role="alert">{{ jsonError }}</small>
        <details>
          <summary>Provider schema</summary>
          <pre>{{ JSON.stringify(schema, null, 2) }}</pre>
        </details>
      </template>
    </template>
  </section>
</template>
<style scoped>
.connection-field {
  min-width: 0;
}
.connection-field .connection-field {
  padding-inline-start: 0.75rem;
  border-inline-start: 1px solid var(--color-border);
}
.array-toolbar {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.connection-array-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: start;
  gap: 0.4rem;
}
.array-action {
  width: 2rem;
  height: 2rem;
  padding: 0;
}
</style>

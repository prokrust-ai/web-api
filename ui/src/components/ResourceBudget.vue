<script setup lang="ts">
import { computed, ref } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import InputNumber from 'primevue/inputnumber'
import InputText from 'primevue/inputtext'
import Button from 'primevue/button'
import FieldHelp from './FieldHelp.vue'
import { object, text } from '../resources'
const props = defineProps<{
  modelValue: JsonObject
  label?: string
  disabled?: boolean
  readOnly?: boolean
  trainingGpu?: boolean
  licensed?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: JsonObject] }>()
const newName = ref(''),
  error = ref('')
const names = computed(() => [
  ...new Set([
    'cpu',
    'memory',
    ...Object.keys(object(props.modelValue.requests)),
    ...Object.keys(object(props.modelValue.limits)),
  ]),
])
const gpuKey = 'nvidia.com/gpu'
const gpuAdded = computed(() => names.value.includes(gpuKey))
const gpuCount = computed(() => {
  const value = object(props.modelValue.limits)[gpuKey] ?? object(props.modelValue.requests)[gpuKey]
  const count = Number(value)
  return Number.isSafeInteger(count) && count > 0 ? count : null
})
const editableNames = computed(() =>
  names.value.filter((name) => !props.trainingGpu || name !== gpuKey),
)
function setGpuCount(count: number | null | undefined) {
  if (typeof count !== 'number' || !Number.isSafeInteger(count) || count <= 0) return
  const quantity = String(count)
  emit('update:modelValue', {
    ...props.modelValue,
    requests: { ...object(props.modelValue.requests), [gpuKey]: quantity },
    limits: { ...object(props.modelValue.limits), [gpuKey]: quantity },
  })
  error.value = ''
}
const prefix = computed(() => props.label || 'Resource budget')
const nameLabel = (name: string) => (name === 'cpu' ? 'CPU' : name === 'memory' ? 'Memory' : name)
function set(section: 'requests' | 'limits', key: string, value: string | undefined) {
  const next = { ...props.modelValue },
    map = { ...object(next[section]) }
  if (value === undefined) delete map[key]
  else map[key] = value
  if (section === 'limits' && !Object.keys(map).length) delete next.limits
  else next[section] = map
  emit('update:modelValue', next)
}
function add() {
  const name = newName.value.trim()
  if (!name || names.value.includes(name)) {
    error.value = 'Enter a unique resource name.'
    return
  }
  if (props.trainingGpu && name === gpuKey) setGpuCount(1)
  else set('requests', name, '')
  newName.value = ''
  error.value = ''
}
function remove(name: string) {
  const next = { ...props.modelValue }
  for (const section of ['requests', 'limits']) {
    const map = { ...object(next[section]) }
    delete map[name]
    if (section === 'limits' && !Object.keys(map).length) delete next[section]
    else next[section] = map
  }
  emit('update:modelValue', next)
}
</script>
<template>
  <section class="budget" :aria-label="prefix">
    <div v-for="name in editableNames" :key="name" class="budget-row">
      <strong>{{ nameLabel(name) }}</strong>
      <div class="limit-field">
        <label class="field-toggle"
          ><input
            type="checkbox"
            :aria-label="prefix + ' Set ' + nameLabel(name) + ' request'"
            :checked="Object.hasOwn(object(modelValue.requests), name)"
            :disabled="disabled || readOnly"
            @change="
              set('requests', name, ($event.target as HTMLInputElement).checked ? '' : undefined)
            " /><span>Request</span
          ><FieldHelp
            :label="prefix + ' ' + nameLabel(name) + ' request'"
            text="Requested Kubernetes quantity. CPU may use cores or millicores; memory uses quantities such as 4Gi. An unset request remains absent; policy and admission still validate the budget."
        /></label>
        <span v-if="readOnly">{{ text(object(modelValue.requests)[name]) || 'Not set' }}</span>
        <InputText
          v-else-if="Object.hasOwn(object(modelValue.requests), name)"
          :model-value="text(object(modelValue.requests)[name])"
          :aria-label="prefix + ' ' + nameLabel(name) + ' request'"
          :disabled="disabled"
          @update:model-value="set('requests', name, String($event))"
        />
      </div>
      <div class="limit-field">
        <label class="field-toggle"
          ><input
            type="checkbox"
            :aria-label="prefix + ' Set ' + nameLabel(name) + ' limit'"
            :checked="Object.hasOwn(object(modelValue.limits), name)"
            :disabled="disabled || readOnly"
            @change="
              set('limits', name, ($event.target as HTMLInputElement).checked ? '' : undefined)
            " /><span>{{ licensed && name === 'cpu' ? 'Limit (required)' : 'Limit' }}</span
          ><FieldHelp
            :label="prefix + ' ' + nameLabel(name) + ' limit'"
            :text="
              licensed && name === 'cpu'
                ? 'Licensed execution requires an explicit positive finite CPU limit. CPU request and cpuWorkers do not establish that limit; request must not exceed limit.'
                : 'Optional upper Kubernetes quantity. Leaving this unset preserves absence; policy and admission still determine allowed budgets.'
            " /></label
        ><span v-if="readOnly">{{ text(object(modelValue.limits)[name]) || 'Not set' }}</span
        ><InputText
          v-else-if="Object.hasOwn(object(modelValue.limits), name)"
          :model-value="text(object(modelValue.limits)[name])"
          :aria-label="prefix + ' ' + nameLabel(name) + ' limit'"
          :disabled="disabled"
          @update:model-value="set('limits', name, String($event))"
        />
      </div>
      <Button
        v-if="!readOnly && !['cpu', 'memory'].includes(name)"
        :label="'Remove resource ' + name"
        text
        severity="secondary"
        :disabled="disabled"
        @click="remove(name)"
      />
    </div>
    <div v-if="trainingGpu && gpuAdded" class="budget-row gpu-row">
      <label class="field">
        <span>NVIDIA GPUs</span>
        <InputNumber
          aria-label="NVIDIA GPUs"
          :model-value="gpuCount"
          :min="1"
          :max-fraction-digits="0"
          :use-grouping="false"
          show-buttons
          :disabled="disabled || readOnly"
          @update:model-value="setGpuCount"
        />
      </label>
      <Button
        v-if="!readOnly"
        type="button"
        label="Remove NVIDIA GPU"
        text
        severity="secondary"
        :disabled="disabled"
        @click="remove(gpuKey)"
      />
    </div>
    <div v-if="!readOnly" class="actions">
      <Button
        v-if="trainingGpu && !gpuAdded"
        type="button"
        label="Add NVIDIA GPU"
        outlined
        :disabled="disabled"
        @click="setGpuCount(1)"
      />
      <label class="field"
        ><span>Additional resource name</span
        ><InputText
          v-model="newName"
          :aria-label="prefix + ' Additional resource name'"
          placeholder="e.g. an accelerator resource"
          :disabled="disabled" /></label
      ><Button label="Add resource" outlined :disabled="disabled" @click="add" />
    </div>
    <p v-if="error" role="alert">{{ error }}</p>
  </section>
</template>
<style scoped>
.budget {
  container: resource-budget / inline-size;
  display: grid;
  gap: 1rem;
  min-width: 0;
}
.budget-row {
  display: grid;
  grid-template-columns: minmax(70px, 0.5fr) repeat(2, minmax(0, 1fr));
  align-items: start;
  gap: 1rem;
  padding: 0.85rem;
  border: 1px solid var(--color-border);
  border-radius: 7px;
  background: var(--color-background);
}
.gpu-row {
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: end;
}
.field-toggle {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.field-toggle > input[type='checkbox'] {
  flex: none;
  width: 1rem;
  height: 1rem;
  margin: 0;
}
.limit-field {
  display: grid;
  gap: 0.5rem;
  min-width: 0;
}
.limit-field :deep(.p-inputtext) {
  width: 100%;
  font-variant-numeric: tabular-nums;
}
.budget > .actions {
  align-items: end;
}
.budget > [role='alert'] {
  color: var(--color-danger);
  margin: 0;
}
.budget-row strong {
  overflow-wrap: anywhere;
}
@container resource-budget (max-width: 440px) {
  .budget-row {
    grid-template-columns: minmax(0, 1fr);
    gap: 0.5rem;
  }
  .budget-row strong {
    border-bottom: 1px solid var(--p-content-border-color);
    padding-bottom: 0.3rem;
  }
}
</style>

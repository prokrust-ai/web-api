<script setup lang="ts">
import { resourceLabel } from '../resource-title'
import { useQueryContext } from '../query-context'

import { fieldHelp } from '../field-help'
import FieldHelp from './FieldHelp.vue'

import { computed, watch } from 'vue'
import Select from 'primevue/select'
import Button from 'primevue/button'
import RefreshButton from './RefreshButton.vue'
import Message from 'primevue/message'
import { type Kind } from '../api'
import { useList, ready, phase } from '../resources'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const context = useQueryContext()
const props = defineProps<{
  kind: Kind
  label: string
  id: string
  readyOnly?: boolean
  disabled?: boolean
  filter?: (r: Resource) => boolean
  unavailableReason?: (r: Resource) => string | undefined
  createLabel?: string
  createDisabled?: boolean
  unscoped?: boolean
  clearable?: boolean
}>()
const model = defineModel<string>({ required: true })
const emit = defineEmits<{ selected: [resource: Resource | undefined]; create: [] }>()
const { rows, loading, error, next, load } = useList(() => props.kind, props.unscoped)
const choices = computed(() =>
  rows.value
    .filter((r) => !props.filter || props.filter(r))
    .map((r) => ({
      name: r.name,
      label: `${resourceLabel(props.kind, r, context?.rows.value)} · ${props.unavailableReason?.(r) || phase(r)}`,
      disabled: !!props.unavailableReason?.(r) || (props.readyOnly && !ready(r)),
    })),
)
watch(
  [model, rows],
  () => {
    const selected = rows.value.find((r) => r.name === model.value)
    if (selected || !model.value) emit('selected', selected)
  },
  { immediate: true },
)
</script>
<template>
  <div class="field">
    <label :for="id"
      ><span>{{ label }}<FieldHelp :label="label" :text="fieldHelp(label)" /></span></label
    ><Select
      :input-id="id"
      :aria-label="label"
      v-model="model"
      :options="choices"
      option-label="label"
      option-value="name"
      option-disabled="disabled"
      :loading="loading"
      :disabled="disabled"
      :show-clear="clearable"
      filter
      placeholder="Select a resource"
      :empty-message="'No resources found. Create one in its workflow step.'"
    >
      <template v-if="createLabel" #footer>
        <div class="picker-create">
          <Button
            :label="createLabel"
            text
            :disabled="disabled || createDisabled"
            @click="emit('create')"
          />
        </div>
      </template> </Select
    ><Message v-if="error" severity="error">{{ error }}</Message>
    <div class="actions">
      <Button
        v-if="next"
        label="Load more choices"
        text
        size="small"
        :disabled="loading || disabled"
        @click="load(true)"
      /><RefreshButton
        label="Refresh choices"
        text
        size="small"
        :disabled="loading || disabled"
        @click="load()"
      />
    </div>
  </div>
</template>
<style scoped>
.picker-create {
  border-top: 1px solid var(--p-content-border-color);
  padding: 0.5rem;
}
</style>

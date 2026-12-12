<script setup lang="ts">
import { computed, useId } from 'vue'
import Select from 'primevue/select'
import Button from 'primevue/button'
import { array, object, text } from '../resources'
import {
  placementOptions,
  placementRoles,
  usePlacementPolicy,
  type PlacementRole,
} from '../placement'
const props = defineProps<{
  modelValue?: string
  role: PlacementRole
  disabled?: boolean
  inherited?: string
  cuda?: boolean
}>()
defineEmits<{ 'update:modelValue': [name: string] }>()
const id = useId()
const { policy, problem, refreshPlacement } = usePlacementPolicy()
const available = computed(() => placementOptions(policy.value, props.role, props.cuda))
const templates = computed(() =>
  Object.entries(object(available.value.templates)).filter(([, v]) =>
    array(object(v).allowedRoles).includes(props.role),
  ),
)
const defaultName = computed(
  () => props.inherited || text(object(object(available.value.defaults)[props.role]).name),
)
const choices = computed(() => [
  {
    name: '',
    label: props.inherited
      ? 'Use preparation default · ' + props.inherited
      : 'Use workspace default' + (defaultName.value ? ' · ' + defaultName.value : ''),
  },
  ...templates.value.map(([name]) => ({ name, label: name })),
  ...(props.modelValue && !templates.value.some(([name]) => name === props.modelValue)
    ? [{ name: props.modelValue, label: props.modelValue + ' (unavailable)' }]
    : []),
])
const selected = computed(() =>
  object(
    object(object(available.value.effective)[props.role])[props.modelValue || defaultName.value],
  ),
)
const rules = computed(() =>
  Object.fromEntries(
    Object.entries(selected.value).filter(([key]) =>
      ['nodeSelector', 'affinity', 'tolerations'].includes(key),
    ),
  ),
)
</script>
<template>
  <section class="field" :aria-label="placementRoles[role] + ' pod placement'">
    <label :for="id">Pod placement · {{ placementRoles[role] }}</label>
    <Select
      :input-id="id"
      :aria-label="'Pod placement · ' + placementRoles[role]"
      :placeholder="choices[0]?.label"
      :model-value="modelValue || ''"
      :options="choices"
      option-label="label"
      option-value="name"
      :disabled="disabled"
      @update:model-value="$emit('update:modelValue', $event)"
    />
    <small v-if="!modelValue && object(available.errors)[role]" role="alert">{{
      object(available.errors)[role]
    }}</small>
    <small v-if="problem"
      >Placement options unavailable. {{ problem }}
      <Button label="Retry placement options" text size="small" @click="refreshPlacement"
    /></small>
    <small v-if="modelValue && !templates.some(([name]) => name === modelValue)" role="alert"
      >This placement is unavailable for {{ placementRoles[role] }}.</small
    >
    <details v-if="Object.keys(rules).length">
      <summary>Scheduling rules</summary>
      <pre>{{ JSON.stringify(rules, null, 2) }}</pre>
    </details>
  </section>
</template>

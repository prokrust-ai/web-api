<script setup lang="ts">
import { computed, ref } from 'vue'
import Button from 'primevue/button'
import { utcCalendarValue } from '../utc-time'
const props = defineProps<{
  modelValue: string
  label: string
  id?: string
  required?: boolean
  disabled?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const error = ref('')
const displayed = computed(() =>
  props.modelValue.endsWith('Z') ? props.modelValue.slice(0, -1).slice(0, 23) : props.modelValue,
)
function update(event: Event) {
  try {
    emit('update:modelValue', utcCalendarValue((event.target as HTMLInputElement).value))
    error.value = ''
  } catch (e) {
    error.value = (e as Error).message
  }
}
function now() {
  emit('update:modelValue', new Date().toISOString())
  error.value = ''
}
</script>
<template>
  <div class="utc-picker">
    <div class="utc-controls">
      <input
        :id="id"
        type="datetime-local"
        step="0.001"
        :value="displayed"
        :aria-label="label"
        :required="required"
        :disabled="disabled"
        @input="update"
      /><Button
        label="Now (UTC)"
        text
        :aria-label="label + ' · Now (UTC)'"
        :disabled="disabled"
        @click="now"
      />
    </div>
    <small>Timezone: UTC · {{ modelValue || 'No time selected' }}</small
    ><small v-if="error" role="alert">{{ error }}</small>
  </div>
</template>
<style scoped>
.utc-picker {
  min-width: 0;
  display: grid;
  gap: 5px;
}
.utc-controls {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  align-items: center;
}
input {
  min-width: 0;
  max-width: 100%;
  border: 1px solid var(--p-form-field-border-color);
  border-radius: 5px;
  padding: 9px;
  font: inherit;
  color: var(--p-text-color);
  background: var(--p-content-background);
}
small {
  overflow-wrap: anywhere;
}
</style>

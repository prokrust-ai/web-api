<script setup lang="ts">
import { expertSignals, signalKeys, type Strengths, type Signal } from '../training-options'
const props = defineProps<{ values: Strengths; partial?: boolean }>()
const emit = defineEmits<{ change: [values: Strengths] }>()
function set(key: Signal, value?: number) {
  const next = { ...props.values }
  if (value === undefined) delete next[key]
  else next[key] = value
  emit('change', next)
}
const help = {
  repeat: 'Adjust the odds of repeat links. Set to zero for first-time links only.',
  discovery: 'Adjust the odds of first-time links. Set to zero for repeat links only.',
  seasonality: 'Scale the learned seasonal share. Set to zero to disable it.',
}
</script>

<template>
  <div class="form-grid">
    <div v-for="key in signalKeys" :key="key" class="field">
      <label v-if="partial">
        <input
          type="checkbox"
          :checked="values[key] !== undefined"
          @change="set(key, ($event.target as HTMLInputElement).checked ? 1 : undefined)"
        />
        Override {{ expertSignals[key] }}
      </label>
      <span v-else>{{ expertSignals[key] }}</span>
      <div class="strength">
        <input
          type="range"
          min="0"
          max="1"
          step="0.01"
          :aria-label="expertSignals[key]"
          :disabled="partial && values[key] === undefined"
          :value="values[key] ?? 1"
          @input="set(key, ($event.target as HTMLInputElement).valueAsNumber)"
        />
        <output>{{
          partial && values[key] === undefined ? 'Inherit' : (values[key] ?? 1).toFixed(2)
        }}</output>
      </div>
      <small class="muted">{{ help[key] }}</small>
    </div>
  </div>
</template>

<style scoped>
.strength {
  display: flex;
  gap: 0.75rem;
  align-items: center;
}
.strength input {
  min-width: 0;
  flex: 1;
}
.strength output {
  font-variant-numeric: tabular-nums;
}
</style>

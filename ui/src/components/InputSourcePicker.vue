<script setup lang="ts">
import Select from 'primevue/select'
import InputText from 'primevue/inputtext'
import ResourcePicker from './ResourcePicker.vue'
import type { SourceKind } from '../source-selection'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{ id: string; label: string; kinds: SourceKind[]; disabled?: boolean }>()
const kind = defineModel<SourceKind>('kind', { required: true })
const name = defineModel<string>({ required: true })
const emit = defineEmits<{ selected: [resource: Resource | undefined] }>()
function changeKind() {
  name.value = ''
  emit('selected', undefined)
}
</script>
<template>
  <fieldset class="source-picker">
    <legend>{{ label }}</legend>
    <div class="source-choices">
      <div class="field">
        <label :for="id + '-kind'">Source kind</label>
        <Select
          :input-id="id + '-kind'"
          aria-label="Source kind"
          v-model="kind"
          :options="props.kinds"
          :disabled="disabled"
          @update:model-value="changeKind"
        />
      </div>
      <ResourcePicker
        :key="kind"
        :id="id"
        v-model="name"
        :kind="kind"
        :label="label + ' resource'"
        :disabled="disabled"
        @selected="emit('selected', $event)"
      />
    </div>
    <div class="field">
      <label :for="id + '-name'">Reference name (may be created later)</label>
      <InputText
        :id="id + '-name'"
        v-model="name"
        :disabled="disabled"
        :aria-describedby="id + '-hint'"
        @update:model-value="emit('selected', undefined)"
      />
      <small :id="id + '-hint'" class="muted">
        {{
          kind === 'TrainingStudy'
            ? 'Work continues when the study publishes its finalized winner.'
            : 'Work continues automatically when the source publishes.'
        }}
      </small>
    </div>
  </fieldset>
</template>

<style scoped>
.source-picker {
  display: grid;
  gap: 0.65rem;
  min-width: 0;
  margin: 0;
  padding: 0.85rem;
  border: 1px solid var(--color-border);
  border-radius: 7px;
}
.source-picker legend {
  padding: 0 0.35rem;
  font-size: 0.9rem;
  font-weight: 650;
}
.source-choices {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 12rem), 1fr));
  gap: 0.65rem;
  align-items: start;
}
</style>

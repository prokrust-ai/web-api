<script setup lang="ts">
import StatusGlyph from './StatusGlyph.vue'
import { computed, onScopeDispose, ref, useId } from 'vue'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { ConnectorProvider } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import Select from 'primevue/select'
import Button from 'primevue/button'
import Message from 'primevue/message'
import RefreshButton from './RefreshButton.vue'
import UiIcon from './UiIcon.vue'
import { errorText, options, providerCatalog, session } from '../api'
import { typeKey } from '../connectors'
import {
  destinationTypes,
  destinationReady,
  type DestinationReference,
} from '../prediction-destination'

const props = defineProps<{ backend: string; modelValue?: DestinationReference; label?: string }>()
const emit = defineEmits<{
  'update:modelValue': [reference: DestinationReference]
  selected: [resource: Resource]
}>()
const pickerId = useId()
const providers = ref<ConnectorProvider[]>([])
const lists = ref<
  { type: { apiVersion: string; kind: string }; label: string; rows: Resource[]; next: string }[]
>([])
const loading = ref(false)
const error = ref('')
let controller = new AbortController()
const choices = computed(() =>
  lists.value.flatMap((list) =>
    list.rows.map((resource) => ({
      value: `${typeKey(list.type)} ${resource.name}`,
      label: `${resource.name} · ${destinationReady(resource) ? 'Ready' : 'Not Ready'} · ${list.label}`,
      disabled: !destinationReady(resource),
      resource,
      provider: list.label,
      reference: { ...list.type, name: resource.name },
    })),
  ),
)
const selected = computed(() =>
  props.modelValue ? `${typeKey(props.modelValue)} ${props.modelValue.name}` : '',
)
function select(value: string) {
  const choice = choices.value.find((entry) => entry.value === value)
  if (!choice || choice.disabled) return
  emit('update:modelValue', choice.reference)
  emit('selected', choice.resource)
}
async function load(more = false) {
  controller.abort()
  const current = (controller = new AbortController())
  loading.value = true
  error.value = ''
  try {
    if (!more) {
      const result = await providerCatalog.listConnectorProviders(
        { namespace: session.namespace },
        options(current.signal),
      )
      if (current.signal.aborted) return
      providers.value = result.providers
      lists.value = destinationTypes(providers.value, props.backend).map((entry) => ({
        type: { apiVersion: entry.form.type!.apiVersion, kind: entry.form.type!.kind },
        label: entry.label,
        rows: [],
        next: '',
      }))
    }
    for (const list of lists.value) {
      if (more && !list.next) continue
      const page = await providerCatalog.listSourceConnections(
        {
          namespace: session.namespace,
          type: list.type,
          continueToken: more ? list.next : '',
          pageSize: 25,
        },
        options(current.signal),
      )
      if (current.signal.aborted) return
      list.rows = more ? [...list.rows, ...page.connections] : page.connections
      list.next = page.continueToken
    }
  } catch (cause) {
    if (!current.signal.aborted) error.value = errorText(cause)
  } finally {
    if (!current.signal.aborted) loading.value = false
  }
}
void load()
onScopeDispose(() => controller.abort())
</script>
<template>
  <div class="field connection-picker">
    <label :for="pickerId">{{ label || 'Destination connection' }}</label>
    <div class="connection-picker-input">
      <Select
        :input-id="pickerId"
        :aria-label="label || 'Destination connection'"
        :model-value="selected"
        :options="choices"
        option-label="label"
        option-value="value"
        option-disabled="disabled"
        :loading="loading"
        filter
        placeholder="Select a Ready connection"
        @update:model-value="select"
      >
        <template #option="{ option }">
          <span class="connection-choice">
            <UiIcon name="link" />
            <span class="connection-choice-name">
              <strong>{{ option.resource.name }}</strong>
              <small>{{ option.provider }}</small>
            </span>
            <StatusGlyph
              in-option
              class="connection-choice-state"
              :value="option.disabled ? 'Not Ready' : 'Ready'"
            />
          </span>
        </template>
      </Select>
      <RefreshButton
        label="Refresh connections"
        outlined
        severity="secondary"
        :disabled="loading"
        @click="load()"
      />
    </div>
    <Message v-if="error" severity="error">{{ error }}</Message>
    <small v-else-if="!loading && !choices.length" class="muted">
      No eligible connections from enabled providers.
    </small>
    <Button
      v-if="lists.some((list) => list.next)"
      class="connection-picker-more"
      label="More connections"
      size="small"
      text
      :disabled="loading"
      @click="load(true)"
    />
  </div>
</template>

<style scoped>
.connection-picker-input {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 7px;
}
.connection-picker-more {
  align-self: flex-start;
}
.connection-choice {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-width: 0;
}
.connection-choice-name {
  display: grid;
  gap: 2px;
  min-width: 0;
  overflow-wrap: anywhere;
  white-space: normal;
}
.connection-choice-name small {
  color: var(--color-muted);
}
.connection-choice-state {
  margin-inline-start: auto;
}
</style>

<script setup lang="ts">
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import Button from 'primevue/button'
import Dialog from 'primevue/dialog'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { catalog, errorText, options, session, type Kind } from '../api'
import { managed } from '../definition-update'
import { explicitTitle } from '../resource-title'
import { refreshRecentQueries } from '../recent-queries'
import UiIcon from './UiIcon.vue'

const props = defineProps<{
  kind: Kind
  resource: Resource
  disabled?: boolean
  showLabel?: boolean
}>()
const emit = defineEmits<{ updated: [resource: Resource] }>()
const editableKinds: Kind[] = [
  'PredictionQuery',
  'TrainingStudy',
  'TrainingRun',
  'PredictionRun',
  'Model',
  'InferenceEndpoint',
  'Graph',
  'Table',
  'GraphSnapshot',
  'TableSnapshot',
]
const visible = ref(false)
const busy = ref(false)
const draft = ref('')
const error = ref('')
const target = shallowRef<Resource>()
const tooLong = computed(() => Array.from(draft.value.trim()).length > 120)
let pending: AbortController | undefined

function open() {
  target.value = props.resource
  draft.value = explicitTitle(props.resource)
  error.value = ''
  visible.value = true
}
function close() {
  pending?.abort()
  visible.value = false
  busy.value = false
}
watch([() => props.resource.uid, () => session.epoch, () => props.kind], close)
onScopeDispose(close)
async function save() {
  const resource = target.value
  if (
    !resource ||
    busy.value ||
    props.disabled ||
    tooLong.value ||
    props.resource.deletionTimestamp
  )
    return
  const title = draft.value.trim()
  if (title === explicitTitle(resource)) return close()
  const { namespace, name, uid, resourceVersion } = resource
  const request = (pending = new AbortController())
  busy.value = true
  error.value = ''
  try {
    const updated = await catalog.setResourceTitle(
      { kind: props.kind, namespace, name, uid, resourceVersion, title },
      options(request.signal),
    )
    if (request.signal.aborted) return
    visible.value = false
    if (props.kind === 'PredictionQuery') void refreshRecentQueries()
    emit('updated', updated)
  } catch (e) {
    if (!request.signal.aborted) error.value = errorText(e)
  } finally {
    if (!request.signal.aborted) busy.value = false
  }
}
</script>
<template>
  <Button
    v-if="
      !resource.deletionTimestamp &&
      resource.uid &&
      resource.resourceVersion &&
      editableKinds.includes(kind) &&
      !managed(resource)
    "
    type="button"
    text
    severity="secondary"
    size="small"
    class="title-edit"
    :label="showLabel ? 'Edit title' : undefined"
    :disabled="disabled"
    :aria-label="`Edit title for ${resource.name}`"
    title="Edit title"
    @click="open"
  >
    <template v-if="!showLabel" #icon><UiIcon name="edit" :size="15" /></template>
  </Button>
  <Dialog
    v-model:visible="visible"
    modal
    header="Edit title"
    :closable="!busy"
    :close-on-escape="!busy"
    :style="{ width: '27rem', maxWidth: '94vw' }"
  >
    <form v-if="target" class="title-form" @submit.prevent="save">
      <code>{{ target.name }}</code>
      <label
        >Display title<InputText
          v-model="draft"
          autofocus
          fluid
          :disabled="busy"
          :invalid="tooLong"
      /></label>
      <small class="muted"
        >Leave blank to use the default. Links and references stay the same.</small
      >
      <Message v-if="tooLong" severity="error">Use at most 120 characters.</Message>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
      <div class="actions">
        <Button
          v-if="explicitTitle(target)"
          label="Clear"
          type="button"
          severity="secondary"
          text
          :disabled="busy || !draft"
          @click="draft = ''"
        />
        <Button
          label="Cancel"
          type="button"
          severity="secondary"
          text
          :disabled="busy"
          @click="close"
        />
        <Button
          label="Save title"
          type="submit"
          :loading="busy"
          :disabled="
            disabled ||
            tooLong ||
            !!resource.deletionTimestamp ||
            draft.trim() === explicitTitle(target)
          "
        />
      </div>
    </form>
  </Dialog>
</template>
<style scoped>
.title-edit {
  flex-shrink: 0;
  padding: 0.35rem;
}
.title-form,
.title-form label {
  display: grid;
  gap: 0.65rem;
  min-width: 0;
}
.title-form code {
  overflow-wrap: anywhere;
  color: var(--color-muted);
}
.title-form .actions {
  justify-content: flex-end;
  margin-top: 0.6rem;
}
</style>

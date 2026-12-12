<script setup lang="ts">
import { protectContextDraft } from '../context-drafts'
import { ref, shallowRef, watch, onScopeDispose } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import Dialog from 'primevue/dialog'
import Button from 'primevue/button'
import Message from 'primevue/message'
import StructuredDiff from './StructuredDiff.vue'
import UiIcon from './UiIcon.vue'
import { catalog, resourceApi, session, options, errorText, type Kind } from '../api'
import { cloneObject } from '../object-draft'
import { randomId } from '../random-id'
import { updateDefinition, DefinitionConflict } from '../definition-update'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  kind: Kind
  name: string
  spec: JsonObject
  existing?: Resource
  buildPlacement?: string
  buildResources?: JsonObject
  validateBeforeCreate?: (spec: JsonObject) => Promise<void>
}>()
const visible = defineModel<boolean>({ required: true })
const emit = defineEmits<{ saved: [resource: Resource]; failed: [message: string] }>()
const error = ref(''),
  busy = ref(false),
  controller = new AbortController()
const reviewed = shallowRef<{
  kind: Kind
  name: string
  namespace: string
  spec: JsonObject
  existing?: Resource
}>()
const conflict = shallowRef<Resource>()
const createdSnapshot = shallowRef<Resource>()
let buildRequestId = ''
let reviewedPlacement = ''
let reviewedBudget: JsonObject | undefined
watch(
  visible,
  (open) => {
    if (open) {
      createdSnapshot.value = undefined
      buildRequestId = randomId()
      reviewedPlacement = props.buildPlacement || ''
      reviewedBudget = props.buildResources ? cloneObject(props.buildResources) : undefined
      reviewed.value = {
        kind: props.kind,
        name: props.name,
        namespace: props.existing?.namespace || session.namespace,
        spec: cloneObject(props.spec),
        existing: props.existing
          ? {
              ...props.existing,
              spec: cloneObject(props.existing.spec),
              labels: { ...props.existing.labels },
              annotations: { ...props.existing.annotations },
            }
          : undefined,
      }
      error.value = ''
      conflict.value = undefined
    }
  },
  { immediate: true },
)
onScopeDispose(() => controller.abort())
protectContextDraft(() => visible.value || busy.value)
async function save() {
  if (busy.value || !reviewed.value) return
  const r = reviewed.value
  busy.value = true
  error.value = ''
  conflict.value = undefined
  try {
    if (!r.existing && !createdSnapshot.value) await props.validateBeforeCreate?.(r.spec)
    const api = resourceApi[r.kind]
    const result =
      createdSnapshot.value ||
      (r.existing && api.update
        ? await updateDefinition(r.kind, r.existing, r.spec, controller.signal)
        : await api.create!(
            { namespace: r.namespace, name: r.name, spec: r.spec },
            options(controller.signal),
          ))
    if (!r.existing && ['TableSnapshot', 'GraphSnapshot'].includes(r.kind)) {
      createdSnapshot.value = result
      await catalog.retrySnapshot(
        {
          namespace: result.namespace,
          kind: r.kind,
          name: result.name,
          uid: result.uid,
          requestId: buildRequestId,
          resources: reviewedBudget,
          ...(reviewedPlacement ? { placementTemplateRef: { name: reviewedPlacement } } : {}),
        },
        options(controller.signal),
      )
    }
    if (!controller.signal.aborted) {
      visible.value = false
      emit('saved', result)
    }
  } catch (e) {
    if (!controller.signal.aborted) {
      if (e instanceof DefinitionConflict) conflict.value = e.latest
      error.value =
        (createdSnapshot.value
          ? 'Snapshot saved; build request did not complete. Retry this request to keep the same snapshot. '
          : '') + errorText(e)
      emit('failed', error.value)
    }
  } finally {
    busy.value = false
  }
}
</script>
<template>
  <Dialog
    v-model:visible="visible"
    modal
    :closable="!busy"
    :close-on-escape="!busy"
    :header="reviewed?.existing ? 'Review changes' : 'Review creation'"
    class="review-workspace review-confirmation"
  >
    <div v-if="reviewed" class="review-body">
      <header class="review-target">
        <UiIcon name="data" :size="20" />
        <div>
          <h2>{{ reviewed.name }}</h2>
          <p class="muted">{{ reviewed.kind }} · {{ reviewed.namespace }}</p>
        </div>
      </header>
      <Message severity="info" role="status">
        {{
          [
            'TrainingRun',
            'TrainingStudy',
            'PredictionRun',
            'TableSnapshot',
            'GraphSnapshot',
            'InferenceEndpoint',
          ].includes(reviewed.kind)
            ? 'This starts cluster work and may consume compute and storage. Review the inputs and resource budget.'
            : 'The server validates the definition after it is saved. Check its status before continuing.'
        }}
      </Message>
      <p v-if="reviewedPlacement">Build pod placement · {{ reviewedPlacement }}</p>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
      <section
        v-if="conflict && reviewed.existing"
        class="review-section"
        aria-label="Concurrent definition changes"
      >
        <h3>Changed in the saved definition</h3>
        <p class="muted">
          Your draft is retained. Return to the editor to compare and reconcile changes.
        </p>
        <StructuredDiff :before="reviewed.existing.spec" :after="conflict.spec || {}" />
      </section>
      <section class="review-section">
        <h3>{{ reviewed.existing ? 'Proposed changes' : 'Definition' }}</h3>
        <StructuredDiff :before="reviewed.existing?.spec" :after="reviewed.spec" />
      </section>
      <section v-if="reviewedBudget" class="review-section">
        <h3>Build resource budget</h3>
        <StructuredDiff :after="reviewedBudget" />
      </section>
    </div>
    <template #footer>
      <Button
        label="Keep editing"
        severity="secondary"
        text
        :disabled="busy"
        @click="visible = false"
      >
        <template #icon><UiIcon name="back" /></template>
      </Button>
      <Button
        :label="reviewed?.existing ? 'Save changes' : 'Create ' + (reviewed?.kind || kind)"
        :loading="busy"
        @click="save"
      >
        <template #icon><UiIcon name="check" /></template>
      </Button>
    </template>
  </Dialog>
</template>

<style scoped>
:global(.review-workspace.review-confirmation.p-dialog) {
  width: min(950px, calc(100vw - 20px));
  height: auto;
  max-height: calc(100dvh - 20px);
}
.review-body {
  display: grid;
  gap: 14px;
  min-width: 0;
  padding-top: 14px;
}
.review-target {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 12px 14px;
  border-radius: 8px;
  background: var(--color-subtle);
  color: var(--color-primary);
}
.review-target h2,
.review-target p,
.review-section h3,
.review-section p {
  margin: 0;
  overflow-wrap: anywhere;
}
.review-target h2 {
  font-size: 1.05rem;
}
.review-target p,
.review-section p {
  font-size: 0.875rem;
}
.review-section {
  display: grid;
  gap: 8px;
  min-width: 0;
}
.review-section h3 {
  font-size: 0.95rem;
}
.review-section :deep(.diff-table thead) {
  background: var(--color-background);
  color: var(--color-muted);
}
@media (max-width: 600px) {
  :global(.review-workspace.review-confirmation.p-dialog) {
    border-radius: 8px;
  }
}
</style>

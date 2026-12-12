<script setup lang="ts">
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import Button from 'primevue/button'
import Message from 'primevue/message'
import ReviewCreate from './ReviewCreate.vue'
import TableSpecEditor from './TableSpecEditor.vue'
import UiIcon from './UiIcon.vue'
import StructuredDiff from './StructuredDiff.vue'
import { catalog, options, errorText } from '../api'
import { object } from '../resources'
import { sameObject } from '../object-draft'
import { updateDefinition, DefinitionConflict } from '../definition-update'
import {
  cloneSpec,
  changedSpecFields,
  tableDefinitionIssues,
  frozenDefinition,
  makeIdSpec,
} from '../table-definition'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { JsonObject } from '@bufbuild/protobuf'
const props = defineProps<{ resource: Resource; focusColumn?: string; makeIdColumn?: string }>()
const emit = defineEmits<{
  saved: [resource: Resource]
  dirty: [value: boolean]
  busy: [value: boolean]
  cancel: []
}>()
const frozen = shallowRef(frozenDefinition(props.resource)),
  latest = shallowRef<Resource>()
const draft = ref<JsonObject>(cloneSpec(props.resource.spec)),
  error = ref(''),
  reviewing = ref(false),
  loading = ref(false),
  applying = ref(false)
const controller = new AbortController()
const repair = computed(() => !!props.makeIdColumn)
function stageRole(name?: string) {
  if (!name) return
  try {
    draft.value = makeIdSpec(object(frozen.value.spec), name)
    error.value = ''
  } catch (e) {
    error.value = errorText(e)
  }
}
stageRole(props.makeIdColumn)
watch(
  () => props.makeIdColumn,
  (name, old) => {
    if (name !== old) stageRole(name)
  },
)
const dirty = computed(() => !sameObject(draft.value, object(frozen.value.spec)))
const issues = computed(() => tableDefinitionIssues(draft.value))
const changes = computed(() => changedSpecFields(object(frozen.value.spec), draft.value))
const busy = computed(() => loading.value || applying.value || reviewing.value)
const ownership = computed(
  () =>
    props.resource.annotations['argocd.argoproj.io/tracking-id'] ||
    props.resource.annotations['meta.helm.sh/release-name'] ||
    props.resource.labels['argocd.argoproj.io/instance'] ||
    (props.resource.labels['app.kubernetes.io/managed-by'] === 'Helm' ? 'Helm' : ''),
)
const replaced = computed(
  () =>
    props.resource.uid !== frozen.value.uid ||
    props.resource.namespace !== frozen.value.namespace ||
    props.resource.name !== frozen.value.name ||
    (!!latest.value &&
      (latest.value.uid !== frozen.value.uid ||
        latest.value.namespace !== frozen.value.namespace ||
        latest.value.name !== frozen.value.name)),
)
const foreignDefinition = computed(
  () => !!latest.value && !sameObject(latest.value.spec, frozen.value.spec),
)
const canSave = computed(
  () =>
    dirty.value &&
    !issues.value.length &&
    !replaced.value &&
    !ownership.value &&
    !foreignDefinition.value &&
    !busy.value,
)
watch(dirty, (value) => emit('dirty', value), { immediate: true })
watch(busy, (value) => emit('busy', value), { immediate: true })
// Health/metadata objects may be replaced every poll, including key-order-only changes.
// Never hydrate an active draft from those objects. Only explicit reload/save replaces it.
watch(
  () => props.resource,
  (current) => {
    if (
      current.uid !== frozen.value.uid ||
      current.namespace !== frozen.value.namespace ||
      current.name !== frozen.value.name
    )
      return
    if (sameObject(current.spec, frozen.value.spec)) {
      if (!dirty.value && !busy.value) frozen.value = frozenDefinition(current)
      if (latest.value && sameObject(latest.value.spec, frozen.value.spec)) latest.value = undefined
    } else latest.value = frozenDefinition(current)
  },
)
function reset(resource = frozen.value) {
  if (
    resource.uid !== frozen.value.uid ||
    resource.namespace !== frozen.value.namespace ||
    resource.name !== frozen.value.name
  )
    return
  frozen.value = frozenDefinition(resource)
  draft.value = cloneSpec(resource.spec)
  latest.value = undefined
  error.value = ''
  reviewing.value = false
  emit('dirty', false)
  emit('busy', false)
}
async function compareLatest() {
  loading.value = true
  error.value = ''
  try {
    const result = await catalog.getTable(
      { namespace: frozen.value.namespace, name: frozen.value.name },
      options(controller.signal),
    )
    if (controller.signal.aborted) return
    if (
      result.uid !== frozen.value.uid ||
      result.namespace !== frozen.value.namespace ||
      result.name !== frozen.value.name
    ) {
      latest.value = frozenDefinition(result)
      throw new Error(
        'Table was replaced. Draft retained; close this editor and select the new Table identity.',
      )
    }
    latest.value = frozenDefinition(result)
  } catch (e) {
    if (!controller.signal.aborted) error.value = errorText(e)
  } finally {
    loading.value = false
  }
}
function saved(resource: Resource) {
  reset(resource)
  emit('saved', resource)
}
async function applyRole() {
  if (!canSave.value || !repair.value) return
  applying.value = true
  error.value = ''
  try {
    const result = await updateDefinition('Table', frozen.value, draft.value, controller.signal)
    if (!controller.signal.aborted) {
      applying.value = false
      emit('busy', false)
      saved(result)
    }
  } catch (e) {
    if (!controller.signal.aborted) {
      error.value = errorText(e)
      if (e instanceof DefinitionConflict && e.latest) latest.value = frozenDefinition(e.latest)
    }
  } finally {
    applying.value = false
  }
}
function cancel() {
  if (busy.value) return
  reset()
  emit('cancel')
}
onScopeDispose(() => controller.abort())
</script>
<template>
  <section class="stack table-definition-editor" aria-label="Table definition editor">
    <header v-if="!repair" class="definition-heading">
      <h2>Table definition</h2>
      <p class="muted">Saving updates the desired generation of {{ frozen.name }}.</p>
    </header>
    <Message v-if="ownership" severity="info"
      >This definition is managed by GitOps or Helm. Prepare changes in its owning repository;
      direct browser save is disabled.</Message
    >
    <section v-if="repair" class="definition-comparison">
      <h3>Make {{ makeIdColumn }} an Id column</h3>
      <p class="muted">Review the proposed semantic role before applying it.</p>
      <StructuredDiff
        :before="object(frozen.spec)"
        :after="draft"
        label="Proposed Table role change"
      />
    </section>
    <TableSpecEditor
      v-else
      v-model="draft"
      :focus-column="focusColumn"
      :disabled="busy || replaced"
    />
    <div class="editor-feedback" aria-live="polite">
      <Message v-if="replaced" severity="warn"
        >Table was replaced. Draft retained; close this editor and select the new identity before
        editing.</Message
      >
      <Message v-if="error && !replaced" severity="warn" role="alert">{{ error }}</Message>
      <Message v-if="issues.length" severity="warn" role="status">
        <strong>Before review</strong>
        <ul>
          <li v-for="issue in issues" :key="issue">{{ issue }}</li>
        </ul>
      </Message>
    </div>
    <section v-if="latest" class="definition-comparison" aria-label="Latest Table comparison">
      <h3>
        {{
          foreignDefinition
            ? 'Table definition changed elsewhere'
            : 'Latest Table has the same definition'
        }}
      </h3>
      <p class="muted">
        Your draft is preserved.
        {{
          foreignDefinition
            ? 'Compare the saved changes before explicitly reloading.'
            : 'Status or metadata changed; saving can safely refresh the concurrency token if the definition is still unchanged.'
        }}
      </p>
      <StructuredDiff
        :before="object(frozen.spec)"
        :after="object(latest.spec)"
        label="Saved definition changes"
      />
      <Button
        label="Use latest definition (discard draft)"
        severity="secondary"
        :disabled="busy || replaced"
        @click="reset(latest)"
      />
    </section>
    <footer class="editor-actions definition-actions">
      <p v-if="dirty" class="muted" aria-live="polite">
        <strong>Draft changes</strong> · {{ changes.join(', ') }}
      </p>
      <div class="actions">
        <Button
          label="Cancel Table editing"
          text
          severity="secondary"
          :disabled="busy"
          @click="cancel"
        />
        <Button
          label="Discard Table draft"
          text
          severity="secondary"
          :disabled="!dirty || busy"
          @click="reset()"
        />
        <Button
          label="Compare latest Table"
          outlined
          :loading="loading"
          :disabled="applying || reviewing"
          @click="compareLatest"
        />
        <Button
          v-if="repair"
          label="Apply role change"
          :disabled="!canSave"
          :loading="applying"
          @click="applyRole"
        >
          <template #icon><UiIcon name="check" /></template>
        </Button>
        <Button v-else label="Review Table changes" :disabled="!canSave" @click="reviewing = true">
          <template #icon><UiIcon name="arrow" /></template>
        </Button>
      </div>
    </footer>
    <ReviewCreate
      v-if="!repair"
      v-model="reviewing"
      kind="Table"
      :name="frozen.name"
      :spec="draft"
      :existing="frozen"
      @saved="saved"
      @failed="error = $event"
    />
  </section>
</template>
<style scoped>
.table-definition-editor,
.editor-feedback {
  min-width: 0;
}
.table-definition-editor {
  gap: 14px;
}
.editor-feedback {
  display: grid;
  gap: 8px;
}
.editor-feedback:empty {
  display: none;
}
.editor-feedback ul {
  margin: 4px 0 0;
  padding-inline-start: 20px;
}
.definition-comparison {
  display: grid;
  gap: 12px;
  min-width: 0;
  padding: 12px 14px;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-background);
}
.definition-comparison :deep(.p-button) {
  justify-self: start;
}
.definition-heading h2,
.definition-comparison h3,
.definition-comparison p,
.definition-actions p {
  margin: 0;
}
.definition-heading p {
  margin: 4px 0 0;
}
.definition-heading p,
.definition-comparison p,
.definition-actions p {
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}
.definition-actions {
  display: grid;
  gap: 8px;
}
.definition-actions .actions {
  justify-content: flex-end;
}
.table-definition-editor :deep(.structured-diff) {
  overflow-wrap: anywhere;
}
</style>

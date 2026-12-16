<script setup lang="ts">
import { computed, ref, shallowRef, onScopeDispose, watch } from 'vue'
import Button from 'primevue/button'
import Dialog from 'primevue/dialog'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import Checkbox from 'primevue/checkbox'
import UiIcon from './UiIcon.vue'
import QueryCascadeReview from './QueryCascadeReview.vue'
import { array, field, text } from '../resources'
import { useQueryContext } from '../query-context'
import { forgetQuery, refreshRecentQueries } from '../recent-queries'
import { randomId } from '../random-id'
import { catalog, resourceApi, options, errorText, type Kind } from '../api'
import type {
  Resource,
  ReviewDeletionResponse,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const queryContext = useQueryContext()
const props = defineProps<{ kind: string; resource: Resource; disabled?: boolean }>()
const emit = defineEmits<{ requested: [resource: Resource] }>()
const visible = ref(false),
  busy = ref(false),
  error = ref(''),
  confirmation = ref(''),
  requested = ref(false),
  removeChildren = ref(false)
watch(removeChildren, () => {
  confirmation.value = ''
})
let childRequestId = ''
const review = shallowRef<ReviewDeletionResponse>(),
  target = shallowRef<Resource>()
const existingIntent = computed(
  () =>
    props.kind === 'TrainingStudy' && field(review.value?.resource?.spec, 'control.deleteChildren'),
)
const cascade = computed(() =>
  props.kind === 'PredictionQuery' ? review.value?.queryCascade : undefined,
)
const resumingCascade = computed(
  () =>
    props.kind === 'PredictionQuery' &&
    review.value?.resource?.annotations['ml.prokrust.ai/query-cascade'] !== undefined,
)
const hasCascade = computed(
  () => !!cascade.value?.children.length || !!cascade.value?.blockers.length,
)
const retention = computed(
  () =>
    review.value?.retentionNotice ||
    (hasCascade.value
      ? 'Deletion removes run workflows. Shared snapshots, source data and stored artifacts are kept.'
      : ''),
)
const cascadeAllowed = computed(
  () =>
    cascade.value?.allowed &&
    cascade.value.permissionsKnown &&
    !!cascade.value.children.length &&
    !cascade.value.blockers.length &&
    !review.value?.managed,
)
const allowed = computed(() => {
  if (hasCascade.value || resumingCascade.value) return removeChildren.value && cascadeAllowed.value
  return review.value?.allowed && (!removeChildren.value || review.value.studyChildren?.allowed)
})
const confirmLabel = computed(() => {
  if (!cascade.value?.children.length) return 'Confirm deletion'
  const count = cascade.value.children.length
  return `Delete query and ${count} ${count === 1 ? 'dependent' : 'dependents'}`
})

// Only resume a persisted request when the server returned its exact targets.
// A changed inventory must never inherit the previous confirmation.
function resumeRequestId(result: ReviewDeletionResponse) {
  const value = result.resource?.annotations['ml.prokrust.ai/query-cascade']
  if (props.kind !== 'PredictionQuery' || value === undefined || !result.queryCascade) return
  const intent: unknown = JSON.parse(value)
  const requestId = field(intent, 'requestId')
  const expected = array(field(intent, 'children'))
  const reviewed = result.queryCascade.children
  if (
    typeof requestId !== 'string' ||
    !requestId ||
    field(intent, 'queryUid') !== result.resource?.uid ||
    !reviewed.length ||
    reviewed.length !== expected.length ||
    !reviewed.every(({ kind, name, uid }, index) => {
      const entry = expected[index]
      return (
        field(entry, 'uid') === uid &&
        field(entry, 'name') === name &&
        field(entry, 'kind') === kind
      )
    })
  )
    throw new Error(
      'The saved deletion request differs from this review. Refresh the query before retrying.',
    )
  return requestId
}

let controller = new AbortController()
const setupRemovers = {
  ArtifactStore: catalog.deleteArtifactStore,
  ProkrustPolicy: catalog.deleteProkrustPolicy,
  BallistaCluster: catalog.deleteBallistaCluster,
}
const remover = computed<(typeof resourceApi)[Kind]['remove'] | undefined>(
  () =>
    resourceApi[props.kind as Kind]?.remove ||
    setupRemovers[props.kind as keyof typeof setupRemovers],
)
async function inspect() {
  if (props.disabled || busy.value) return
  controller.abort()
  controller = new AbortController()
  target.value = props.resource
  visible.value = true
  busy.value = true
  review.value = undefined
  error.value = ''
  confirmation.value = ''
  removeChildren.value = false
  childRequestId = randomId()
  try {
    const result = await catalog.reviewDeletion(
      {
        namespace: target.value.namespace,
        kind: props.kind,
        name: target.value.name,
        uid: target.value.uid,
      },
      options(controller.signal),
    )
    if (controller.signal.aborted) return
    if (result.resource?.uid !== target.value.uid)
      throw new Error(
        'Resource identity changed. Close this review and select its current identity.',
      )
    const resume = resumeRequestId(result)
    review.value = result
    if (resume) {
      removeChildren.value = true
      childRequestId = resume
    } else if (existingIntent.value) {
      removeChildren.value = true
      childRequestId = text(field(existingIntent.value, 'requestId'))
    }
  } catch (e) {
    if (!controller.signal.aborted) error.value = errorText(e)
  } finally {
    if (!controller.signal.aborted) busy.value = false
  }
}
async function remove() {
  const frozen = review.value?.resource,
    method = remover.value
  if (!frozen || !method || !allowed.value || confirmation.value !== frozen.name || busy.value)
    return
  busy.value = true
  error.value = ''
  try {
    const result = await method(
      {
        namespace: frozen.namespace,
        name: frozen.name,
        uid: frozen.uid,
        resourceVersion: frozen.resourceVersion,
        ...(removeChildren.value && cascade.value
          ? { queryCascade: { requestId: childRequestId, children: cascade.value.children } }
          : removeChildren.value && review.value?.studyChildren
            ? {
                studyChildren: {
                  requestId: childRequestId,
                  children: review.value.studyChildren.children,
                },
              }
            : {}),
      },
      options(controller.signal),
    )
    if (controller.signal.aborted) return
    if (!result.deletionRequested)
      throw new Error('Deletion was not requested. Refresh resource status.')
    if (props.kind === 'PredictionQuery') {
      forgetQuery(frozen.uid)
      // The index refreshes its own first page after deletion.
      if (queryContext) void refreshRecentQueries()
    }
    requested.value = true
    visible.value = false
    emit('requested', result.resource || frozen)
  } catch (e) {
    if (!controller.signal.aborted) {
      error.value = errorText(e) + ' Review the current resource before retrying.'
      review.value = undefined
    }
  } finally {
    if (!controller.signal.aborted) busy.value = false
  }
}
onScopeDispose(() => controller.abort())
</script>
<template>
  <Button
    v-if="remover"
    :label="
      requested || resource.deletionTimestamp
        ? 'Deletion pending'
        : kind === 'PredictionQuery' && resource.annotations['ml.prokrust.ai/query-cascade']
          ? 'Resume deletion…'
          : 'Delete…'
    "
    severity="danger"
    text
    :disabled="disabled || requested || !!resource.deletionTimestamp"
    @click="inspect"
  />
  <Dialog
    v-model:visible="visible"
    modal
    :header="'Delete ' + kind"
    :closable="!busy"
    :close-on-escape="!busy"
    class="review-workspace deletion-review"
  >
    <div class="deletion-body">
      <header v-if="target" class="deletion-target">
        <UiIcon name="warning" :size="20" />
        <div>
          <h2>{{ target.name }}</h2>
          <p>{{ kind }} · {{ target.namespace }}</p>
        </div>
      </header>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
      <p v-if="busy && !review" class="muted" role="status">
        Checking authorization, references and retention…
      </p>
      <template v-if="review">
        <Message v-if="!review.allowed && !hasCascade" severity="warn">
          {{ review.reason || 'Deletion is unavailable for this resource.' }}
        </Message>
        <section
          v-if="retention || review.managed || review.finalizers.length"
          class="deletion-section"
        >
          <h3>Retention and cleanup</h3>
          <p v-if="retention">{{ retention }}</p>
          <p v-if="review.managed">Managed by Helm or GitOps. Change its owning configuration.</p>
          <p v-if="review.finalizers.length">
            Deletion may remain pending while controllers complete cleanup. Finalizers:
            {{ review.finalizers.join(', ') }}.
          </p>
        </section>
        <section
          v-if="kind === 'TrainingStudy' && review.studyChildren"
          class="deletion-section"
          aria-label="Study child removal"
        >
          <h3>Child training runs</h3>
          <label class="actions" for="remove-study-children">
            <Checkbox
              v-model="removeChildren"
              binary
              :disabled="busy || !!existingIntent || !review.studyChildren.allowed"
              input-id="remove-study-children"
            />
            <span
              >Also delete child training runs ({{ review.studyChildren.children.length }})</span
            >
          </label>
          <p v-if="!removeChildren" class="muted">
            Child run history, shared snapshots, Models and stored artifacts are retained by
            default.
          </p>
          <Message v-if="review.studyChildren.activeCount" severity="warn">
            {{ review.studyChildren.activeCount }} child runs are active or still cleaning up.
            Selected removal waits for normal cancellation and cleanup; completion can remain
            pending or blocked.
          </Message>
          <Message v-if="existingIntent" severity="info">
            The existing immutable request uses the original reviewed child identities.
          </Message>
          <Message v-if="!review.studyChildren.allowed" severity="warn">
            {{ review.studyChildren.reason || 'Child removal could not be authorized.' }}
          </Message>
          <ul v-if="removeChildren">
            <li v-for="child in review.studyChildren.children" :key="child.uid">
              TrainingRun/{{ child.name }}
            </li>
          </ul>
        </section>
        <QueryCascadeReview
          v-if="cascade && hasCascade"
          v-model="removeChildren"
          :cascade="cascade"
          :resuming="resumingCascade"
          :disabled="busy || !cascadeAllowed"
        />
        <section v-else-if="review.dependants.length" class="deletion-section">
          <h3>Known dependant resources</h3>
          <ul>
            <li v-for="entry in review.dependants" :key="entry.uid">
              {{ entry.kind }}/{{ entry.name }}
            </li>
          </ul>
        </section>
        <div v-if="allowed" class="field deletion-confirmation">
          <label for="delete-confirmation"
            >Type {{ review.resource?.name }} to confirm resource deletion</label
          >
          <InputText
            id="delete-confirmation"
            v-model="confirmation"
            :disabled="busy"
            autocomplete="off"
          />
        </div>
      </template>
    </div>
    <template #footer>
      <Button
        label="Keep resource"
        text
        severity="secondary"
        :disabled="busy"
        @click="visible = false"
      />
      <Button v-if="error && !review" label="Review again" :disabled="busy" @click="inspect" />
      <Button
        v-else
        :label="confirmLabel"
        severity="danger"
        :disabled="busy || !allowed || confirmation !== review?.resource?.name"
        :loading="busy && !!review"
        @click="remove"
      />
    </template>
  </Dialog>
</template>

<style scoped>
:global(.review-workspace.deletion-review.p-dialog) {
  width: min(680px, calc(100vw - 20px));
  height: auto;
  max-height: calc(100dvh - 20px);
}
.deletion-body {
  display: grid;
  gap: 14px;
  min-width: 0;
  padding-top: 14px;
}
.deletion-target {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 12px 14px;
  border-radius: 8px;
  background: var(--color-danger-soft);
  color: var(--color-danger);
}
.deletion-target h2,
.deletion-target p,
.deletion-body p,
.deletion-section h3 {
  margin: 0;
  overflow-wrap: anywhere;
}
.deletion-target h2 {
  font-size: 1.05rem;
}
.deletion-target p,
.deletion-section p {
  font-size: 0.875rem;
}
.deletion-section {
  display: grid;
  gap: 8px;
  min-width: 0;
}
.deletion-section h3 {
  font-size: 0.95rem;
}
.deletion-section ul {
  margin: 0;
  padding-inline-start: 20px;
  overflow-wrap: anywhere;
}
.deletion-confirmation {
  border-top: 1px solid var(--color-border);
  padding-top: 12px;
}
@media (max-width: 600px) {
  :global(.review-workspace.deletion-review.p-dialog) {
    border-radius: 8px;
  }
  :global(.deletion-review .p-dialog-footer) {
    flex-wrap: wrap;
  }
  :global(.deletion-review .p-dialog-footer .p-button-label) {
    white-space: normal;
  }
}
</style>

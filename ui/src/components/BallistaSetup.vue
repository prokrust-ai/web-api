<script setup lang="ts">
import PodPlacement from './PodPlacement.vue'
import { placementName, setPlacement } from '../placement'
import { computed, ref, shallowRef, watch, onScopeDispose } from 'vue'
import { Code, ConnectError } from '@connectrpc/connect'
import Button from 'primevue/button'
import StatusGlyph from './StatusGlyph.vue'
import RefreshButton from './RefreshButton.vue'
import Dialog from 'primevue/dialog'
import Message from 'primevue/message'
import StructuredFields from './StructuredFields.vue'
import StructuredDiff from './StructuredDiff.vue'
import FieldTree from './FieldTree.vue'
import DeleteResource from './DeleteResource.vue'
import ResourceHealth from './ResourceHealth.vue'
import { ballistaSchema } from '../config-schemas'
import { cloneObject, sameObject } from '../object-draft'
import { frozenDefinition } from '../table-definition'
import { updateWithBaseline, DefinitionConflict } from '../definition-update'
import { catalog, options, session, errorText } from '../api'
import type {
  Resource,
  SetupResourceCapabilities,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { JsonObject } from '@bufbuild/protobuf'
const placementControls = [
  { role: 'ballistaScheduler', key: 'schedulerPlacementTemplateRef' },
  { role: 'ballistaExecutor', key: 'executorPlacementTemplateRef' },
  { role: 'ballistaProbe', key: 'probePlacementTemplateRef' },
] as const
const props = defineProps<{ capabilities?: SetupResourceCapabilities }>()
const emit = defineEmits<{ dirty: [value: boolean] }>()
const current = shallowRef<Resource>(),
  baseline = shallowRef<Resource>(),
  latest = shallowRef<Resource>(),
  draft = ref<JsonObject>({}),
  initial = ref<JsonObject>({}),
  state = ref('Not loaded'),
  error = ref(''),
  busy = ref(false),
  loading = ref(false),
  review = shallowRef<{ spec: JsonObject; baseline?: Resource }>()
const controller = new AbortController(),
  namespace = session.namespace
const dirty = computed(() => !sameObject(draft.value, initial.value))
const managed = computed(() =>
  [current.value, baseline.value].some(
    (r) =>
      r &&
      (r.annotations['argocd.argoproj.io/tracking-id'] ||
        r.annotations['meta.helm.sh/release-name'] ||
        r.labels['app.kubernetes.io/managed-by'] === 'Helm' ||
        r.labels['argocd.argoproj.io/instance']),
  ),
)
const allowed = computed(
  () =>
    !!props.capabilities?.known &&
    state.value === (baseline.value ? 'Present' : 'Absent') &&
    (baseline.value ? props.capabilities.update : props.capabilities.create) &&
    !managed.value &&
    !latest.value,
)
watch(dirty, (value) => emit('dirty', value), { immediate: true })
function hydrate(resource?: Resource) {
  baseline.value = resource ? frozenDefinition(resource) : undefined
  draft.value = cloneObject(resource?.spec || {})
  initial.value = cloneObject(draft.value)
  latest.value = undefined
}
async function load(reload = false) {
  if (loading.value || busy.value || review.value) return
  if (!props.capabilities?.known) {
    state.value = 'Authorization unknown'
    return
  }
  if (!props.capabilities.get) {
    state.value = 'Forbidden'
    return
  }
  loading.value = true
  error.value = ''
  try {
    const result = await catalog.getBallistaCluster(
      { namespace, name: 'default' },
      options(controller.signal),
    )
    if (controller.signal.aborted) return
    current.value = result
    state.value = 'Present'
    if ((!baseline.value && !dirty.value) || reload) hydrate(result)
    else if (
      baseline.value &&
      (baseline.value.uid !== result.uid || !sameObject(baseline.value.spec, result.spec))
    )
      latest.value = frozenDefinition(result)
    else latest.value = undefined
  } catch (e) {
    if (controller.signal.aborted) return
    if (e instanceof ConnectError && e.code === Code.NotFound) {
      state.value = 'Absent'
      current.value = undefined
      if (reload) hydrate()
    } else if (e instanceof ConnectError && e.code === Code.PermissionDenied)
      state.value = 'Forbidden'
    else {
      state.value = 'Read failed'
      error.value = errorText(e)
    }
  } finally {
    loading.value = false
  }
}
function begin() {
  if (!allowed.value) return
  review.value = {
    spec: cloneObject(draft.value),
    baseline: baseline.value ? frozenDefinition(baseline.value) : undefined,
  }
}
async function save() {
  const captured = review.value
  if (!captured || busy.value || !allowed.value) return
  busy.value = true
  error.value = ''
  try {
    const saved = captured.baseline
      ? await updateWithBaseline({
          baseline: captured.baseline,
          spec: captured.spec,
          get: catalog.getBallistaCluster,
          update: catalog.updateBallistaCluster,
          signal: controller.signal,
        })
      : await catalog.createBallistaCluster(
          { namespace, name: 'default', spec: captured.spec },
          options(controller.signal),
        )
    if (!controller.signal.aborted) {
      current.value = saved
      state.value = 'Present'
      hydrate(saved)
      review.value = undefined
    }
  } catch (e) {
    if (!controller.signal.aborted) {
      if (e instanceof DefinitionConflict && e.latest) latest.value = e.latest
      error.value = errorText(e)
    }
  } finally {
    busy.value = false
  }
}
function download() {
  const url = URL.createObjectURL(
    new Blob(
      [
        JSON.stringify(
          {
            apiVersion: 'platform.prokrust.ai/v1beta1',
            kind: 'BallistaCluster',
            metadata: { namespace, name: 'default' },
            spec: draft.value,
          },
          null,
          2,
        ) + '\n',
      ],
      { type: 'application/json' },
    ),
  )
  const a = document.createElement('a')
  a.href = url
  a.download = 'ballista-default.json'
  a.click()
  URL.revokeObjectURL(url)
}
watch([() => props.capabilities?.known, () => props.capabilities?.get], () => void load(), {
  immediate: true,
})
const timer = setInterval(() => void load(), 10000)
onScopeDispose(() => {
  controller.abort()
  clearInterval(timer)
})
</script>
<template>
  <section
    id="ballista"
    class="panel stack settings-card"
    aria-label="Default BallistaCluster setup"
  >
    <header class="settings-card-header">
      <div>
        <h2>BallistaCluster/default</h2>
        <p>On-demand compute starts for admitted work and sleeps when idle.</p>
      </div>
      <div class="actions">
        <StatusGlyph v-if="dirty" value="Unsaved draft" severity="info" />
        <StatusGlyph
          v-if="state !== 'Present'"
          :value="state === 'Absent' ? 'Missing' : state"
          :severity="state === 'Not loaded' ? 'secondary' : 'warn'"
        />
        <RefreshButton
          label="Refresh Ballista"
          severity="secondary"
          :loading="loading"
          :disabled="busy"
          @click="load()"
        />
      </div>
    </header>
    <Message v-if="error && !review" severity="error" role="alert"
      >{{ error }} Draft retained.</Message
    >
    <Message v-if="state === 'Forbidden' || state === 'Authorization unknown'" severity="warn">
      Ballista configuration is unreadable for this identity. Direct save is unavailable.
    </Message>
    <Message v-if="managed" severity="info">
      GitOps or Helm owns this BallistaCluster. Update its owning repository or release.
    </Message>
    <Message v-if="latest" severity="warn">
      The Ballista definition changed or was replaced elsewhere. Compare it with the saved version
      or reload explicitly before saving.
    </Message>
    <div class="settings-split">
      <div class="settings-card-section settings-field-group">
        <h3>Configuration</h3>
        <p v-if="state === 'Absent'" class="muted">
          Before review, enter verified release images and the policy-approved scheduler and
          executor budgets.
        </p>
        <PodPlacement
          v-for="item in placementControls"
          :key="item.key"
          :role="item.role"
          :model-value="placementName(draft, item.key)"
          :disabled="busy || !!review || !allowed"
          @update:model-value="draft = setPlacement(draft, item.key, $event)"
        />
        <StructuredFields
          v-model="draft"
          :schema="ballistaSchema"
          label="Ballista configuration"
          path-prefix="Ballista"
          :disabled="busy || !!review"
          :read-only="!allowed"
        />
      </div>
      <aside class="settings-aside" aria-label="Ballista runtime">
        <div class="panel settings-card-section">
          <h3>Runtime status</h3>
          <ResourceHealth v-if="state === 'Present' && current" :resource="current" />
          <p class="muted">
            Ready indicates the live scheduler and executors passed a remote query.
          </p>
        </div>
        <template v-if="state === 'Present' && current">
          <section v-if="current.status?.capacity" class="panel" aria-label="Ballista capacity">
            <h3>Capacity</h3>
            <FieldTree :value="current.status.capacity" />
          </section>
          <section class="panel" aria-label="Ballista scheduler health">
            <h3>Scheduler</h3>
            <FieldTree :value="current.status?.scheduler || {}" />
          </section>
          <section class="panel" aria-label="Ballista executor health">
            <h3>Executors</h3>
            <FieldTree :value="current.status?.executors || {}" />
          </section>
        </template>
      </aside>
    </div>
    <section v-if="latest" class="settings-card-section">
      <h3>Latest saved Ballista definition</h3>
      <StructuredDiff :before="baseline?.spec" :after="latest.spec || {}" />
    </section>
    <div class="settings-actions">
      <div class="actions">
        <DeleteResource
          v-if="current"
          kind="BallistaCluster"
          :resource="current"
          :disabled="dirty || busy || !!review"
          @requested="load()"
        />
        <Button
          label="Reload Ballista (discard draft)"
          severity="secondary"
          text
          :disabled="busy || !!review"
          @click="load(true)"
        />
      </div>
      <div class="actions">
        <Button label="Export Ballista manifest" severity="secondary" outlined @click="download" />
        <Button
          label="Review Ballista save"
          :disabled="!allowed || (!!baseline && !dirty)"
          @click="begin"
        />
      </div>
    </div>
    <Dialog
      :visible="!!review"
      modal
      header="Review Ballista save"
      class="review-workspace"
      :closable="!busy"
      :close-on-escape="!busy"
      @update:visible="
        (value) => {
          if (!value && !busy) review = undefined
        }
      "
      ><p>
        Save BallistaCluster/default in {{ namespace }}. The controller may reconcile scheduler and
        executor workloads. No IAM/RBAC grant is created.
      </p>
      <StructuredDiff v-if="review" :before="review.baseline?.spec" :after="review.spec" /><Message
        v-if="error"
        severity="error"
        role="alert"
        >{{ error }}</Message
      ><template #footer
        ><Button
          label="Keep Ballista draft"
          severity="secondary"
          :disabled="busy"
          @click="review = undefined" /><Button
          label="Confirm Ballista save"
          :loading="busy"
          :disabled="!allowed"
          @click="save" /></template
    ></Dialog>
  </section>
</template>

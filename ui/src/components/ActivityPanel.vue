<script setup lang="ts">
import {
  computed,
  nextTick,
  onScopeDispose,
  provide,
  reactive,
  ref,
  shallowRef,
  useId,
  watch,
} from 'vue'
import Button from 'primevue/button'
import Dialog from 'primevue/dialog'
import Message from 'primevue/message'
import { defineAsyncComponent } from 'vue'
import ActivityInspector from './ActivityInspector.vue'
import ActivityRequest from './ActivityRequest.vue'
import UiIcon from './UiIcon.vue'
import {
  activityExpansionKey,
  activityGroup,
  type ActivityGroup,
  type ExpansionMode,
} from '../activity'
import { catalog, options, session, errorText } from '../api'
import type {
  ActivityNode,
  ActivityReference,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'

const PreparationControls = defineAsyncComponent(() => import('./SnapshotPreparation.vue'))
const props = defineProps<{
  rootRef?: { namespace: string; kind: string; name: string; uid: string }
  routedInspection?: boolean
  inspection?: ActivityReference
}>()
const emit = defineEmits<{ 'update:inspection': [reference?: ActivityReference] }>()
const roots = shallowRef<ActivityNode[]>([])
const embeddedRoot = shallowRef<ActivityNode>()
const panel = ref<HTMLElement>()
const inspectorId = useId()
const detailPercent = ref(35)
function resizeDetail(value: number) {
  detailPercent.value = Math.max(25, Math.min(65, Math.round(value)))
}
function resizeKey(event: KeyboardEvent) {
  const next = {
    ArrowLeft: detailPercent.value + 5,
    ArrowRight: detailPercent.value - 5,
    Home: 25,
    End: 65,
  }[event.key]
  if (next === undefined) return
  event.preventDefault()
  resizeDetail(next)
}
function resizePointer(event: PointerEvent) {
  const handle = event.currentTarget as HTMLElement
  if (!event.isPrimary || !handle.hasPointerCapture(event.pointerId)) return
  const bounds = handle.parentElement!.getBoundingClientRect()
  resizeDetail(((bounds.right - event.clientX) / bounds.width) * 100)
}
const lastUpdated = ref<Date>()
const error = ref(''),
  busy = ref(false),
  next = ref(''),
  refresh = ref(0)
const filters = ['All', 'Active', 'Needs attention', 'Finished'] as const
const filter = ref<(typeof filters)[number]>('All')
const expansion = reactive({ roots: new Map(), rows: new Map() })
provide(activityExpansionKey, expansion)
let revision = 0
const rootKey = computed(() =>
  props.rootRef
    ? [props.rootRef.namespace, props.rootRef.kind, props.rootRef.name, props.rootRef.uid].join('/')
    : '',
)
const visibleGroup = (group: ActivityGroup) => filter.value === 'All' || group === filter.value
const groupRank = { Active: 0, 'Needs attention': 1, Finished: 2 }
const sortedRoots = computed(() =>
  [...roots.value].sort(
    (a, b) => groupRank[activityGroup(a)] - groupRank[activityGroup(b)] || a.id.localeCompare(b.id),
  ),
)
const visibleRoots = computed(() =>
  sortedRoots.value.filter((node) => visibleGroup(activityGroup(node))),
)
const embeddedVisible = computed(
  () => !embeddedRoot.value || visibleGroup(activityGroup(embeddedRoot.value)),
)
const counts = computed(() => {
  const observed = props.rootRef ? (embeddedRoot.value ? [embeddedRoot.value] : []) : roots.value
  const result = { All: observed.length, Active: 0, 'Needs attention': 0, Finished: 0 }
  for (const node of observed) result[activityGroup(node)]++
  return result
})
function expand(mode: ExpansionMode) {
  revision++
  const ids = props.rootRef
    ? embeddedVisible.value
      ? [rootKey.value]
      : []
    : visibleRoots.value.map(({ id }) => id)
  ids.forEach((id) => expansion.roots.set(id, { mode, revision }))
}

const localSelection = shallowRef<ActivityReference>()
const selected = computed(() => (props.routedInspection ? props.inspection : localSelection.value))
const preparationVisible = computed(() => selected.value?.kind === 'SnapshotPreparation')
let invocation: { uid: string; trigger: HTMLElement } | undefined
const inspectorTarget = shallowRef<Element | string>('body')
function select(reference?: ActivityReference) {
  if (props.routedInspection) emit('update:inspection', reference)
  else localSelection.value = reference
}
function inspect(reference: ActivityReference, trigger: HTMLElement) {
  invocation = { uid: reference.uid, trigger }
  inspectorTarget.value = panel.value?.closest('.p-dialog') || 'body'
  select(reference)
}
watch(selected, async (reference, previous) => {
  if (reference || !previous) return
  const trigger =
    invocation?.uid === previous.uid
      ? invocation.trigger
      : panel.value?.querySelector<HTMLElement>(
          '.activity-resource.selected > .activity-row .activity-name[aria-pressed="true"]',
        )
  invocation = undefined
  await nextTick()
  if (selected.value) return
  if (trigger?.isConnected && trigger.getClientRects().length)
    trigger.focus({ preventScroll: true })
  else panel.value?.focus({ preventScroll: true })
})
function closeDetail() {
  select()
}

let controller = new AbortController()
let timer: ReturnType<typeof setTimeout> | undefined
let pages = 1
async function load(more = false, manual = false) {
  if (busy.value) return
  if (manual) refresh.value++
  if (props.rootRef) return
  busy.value = true
  const signal = controller.signal
  try {
    let token = more ? next.value : ''
    const values: ActivityNode[] = more ? [...roots.value] : []
    for (let page = 0; page < (more ? 1 : pages); page++) {
      const result = await catalog.listActivities(
        { namespace: session.namespace, pageSize: 20, pageToken: token },
        options(signal),
      )
      if (signal.aborted) return
      values.push(...result.roots)
      token = result.nextPageToken
      if (!token) break
    }
    roots.value = [...new Map(values.map((node) => [node.id, node])).values()]
    next.value = token
    lastUpdated.value = new Date()
    if (more) pages++
    error.value = ''
  } catch (cause) {
    if (!signal.aborted) error.value = errorText(cause)
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
function schedule() {
  const signal = controller.signal
  timer = setTimeout(async () => {
    await load()
    if (!signal.aborted) schedule()
  }, 5000)
}
watch(
  () => [rootKey.value, session.epoch, session.namespace],
  () => {
    controller.abort()
    controller = new AbortController()
    clearTimeout(timer)
    roots.value = []
    embeddedRoot.value = undefined
    lastUpdated.value = undefined
    next.value = ''
    pages = 1
    busy.value = false
    error.value = ''
    expansion.roots.clear()
    expansion.rows.clear()
    localSelection.value = undefined
    void load()
    if (!props.rootRef) schedule()
  },
  { immediate: true },
)
onScopeDispose(() => {
  controller.abort()
  clearTimeout(timer)
})
</script>
<template>
  <section ref="panel" class="activity-queue" aria-label="Activity queue" tabindex="-1">
    <header class="activity-header" :class="{ 'activity-header-embedded': !routedInspection }">
      <slot name="heading" />
      <div class="activity-refresh">
        <span v-if="routedInspection && lastUpdated && !error" class="activity-live">
          Live updates
        </span>
        <button
          type="button"
          class="activity-refresh-button"
          aria-label="Refresh activity"
          :disabled="busy"
          @click="load(false, true)"
        >
          <UiIcon name="refresh" :size="15" />
          Refresh
        </button>
      </div>
    </header>
    <div class="activity-toolbar">
      <div class="activity-filters" role="group" aria-label="Activity state">
        <button
          v-for="option in filters"
          :key="option"
          type="button"
          :aria-pressed="filter === option"
          :data-filter="option"
          @click="filter = option"
        >
          {{ option }} <span>{{ counts[option] }}</span>
        </button>
      </div>
      <div class="activity-expansion" role="group" aria-label="Dependency expansion">
        <button type="button" @click="expand('one')">Expand one level</button>
        <button type="button" @click="expand('all')">Expand all</button>
        <button type="button" @click="expand('none')">Collapse all</button>
      </div>
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <div
      class="activity-columns"
      :style="{ '--activity-detail-width': detailPercent + '%' }"
      :class="{ 'has-inspector': routedInspection && selected && !preparationVisible }"
    >
      <div class="activity-table">
        <div class="activity-table-heading" aria-hidden="true">
          <span>Resource / dependency</span><span>State</span><span>Age</span>
        </div>
        <ActivityRequest
          v-if="rootRef"
          v-show="embeddedVisible"
          :key="rootKey"
          :activity-key="rootKey"
          :root-ref="rootRef"
          :visible="embeddedVisible"
          :selected="selected"
          :refresh="refresh"
          @observed="embeddedRoot = $event"
          @inspect="inspect"
        />
        <template v-else>
          <template v-for="root in sortedRoots" :key="root.id">
            <ActivityRequest
              v-if="root.resourceRef"
              v-show="visibleGroup(activityGroup(root))"
              :activity-key="root.id"
              :root-ref="root.resourceRef"
              :initial="root"
              :visible="visibleGroup(activityGroup(root))"
              :selected="selected"
              :refresh="refresh"
              @inspect="inspect"
            />
            <Message v-else-if="visibleGroup(activityGroup(root))" severity="warn">{{
              root.message || root.unavailableReason
            }}</Message>
          </template>
          <p v-if="busy && !roots.length" class="activity-empty" role="status">
            Loading activities…
          </p>
          <Button
            v-if="next"
            class="activity-more"
            label="Load more activities"
            text
            :disabled="busy"
            @click="load(true)"
          />
        </template>
        <p v-if="rootRef ? !embeddedVisible : !busy && !visibleRoots.length" class="activity-empty">
          {{
            filter === 'All'
              ? 'No visible activities in this namespace.'
              : 'No loaded activities match this filter.'
          }}
        </p>
        <footer v-if="!rootRef && lastUpdated" class="activity-table-footer">
          <span
            >{{ next ? `${visibleRoots.length} loaded` : visibleRoots.length }}
            {{ visibleRoots.length === 1 ? 'activity' : 'activities' }} · dependencies
            included</span
          >
          <time :datetime="lastUpdated.toISOString()" :title="lastUpdated.toLocaleString()">
            Updated {{ lastUpdated.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) }}
          </time>
        </footer>
      </div>
      <div
        v-if="routedInspection && selected && !preparationVisible"
        class="activity-splitter"
        role="separator"
        tabindex="0"
        aria-label="Activity detail width"
        aria-orientation="vertical"
        :aria-controls="inspectorId"
        :aria-valuemin="25"
        :aria-valuemax="65"
        :aria-valuenow="detailPercent"
        :aria-valuetext="detailPercent + '%'"
        @keydown="resizeKey"
        @pointerdown="
          (e) => {
            if (e.isPrimary && e.button === 0)
              (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
          }
        "
        @pointermove="resizePointer"
      />
      <Teleport
        v-if="selected && !preparationVisible"
        :to="inspectorTarget"
        :disabled="routedInspection"
      >
        <ActivityInspector
          :id="inspectorId"
          :reference="selected"
          :refresh="refresh"
          :embedded="!routedInspection"
          @close="closeDetail"
        />
      </Teleport>
    </div>
    <Dialog
      :visible="preparationVisible"
      modal
      header="Review or recover preparation"
      class="review-workspace"
      @update:visible="(visible) => !visible && closeDetail()"
    >
      <PreparationControls
        v-if="preparationVisible && selected?.kind === 'SnapshotPreparation'"
        :key="selected.uid"
        :preparation-ref="selected"
        :show-activity="false"
      />
    </Dialog>
  </section>
</template>
<style scoped>
.activity-queue {
  display: grid;
  gap: 16px;
  min-width: 0;
  color: var(--color-text, #182230);
  --activity-state-width: 60px;
  --activity-age-width: 56px;
  --activity-actions-width: 25px;
  --activity-row-padding: 16px;
}
.activity-header,
.activity-toolbar,
.activity-filters,
.activity-expansion,
.activity-refresh {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
.activity-header,
.activity-toolbar {
  justify-content: space-between;
}
.activity-header:not(.activity-header-embedded) {
  margin-bottom: 10px;
}
.activity-header-embedded {
  justify-content: flex-end;
}
.activity-refresh {
  gap: 18px;
}
.activity-live {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--color-muted);
  font-size: 12px;
}
.activity-live::before {
  content: '';
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--color-primary);
}
.activity-toolbar button,
.activity-refresh-button {
  min-height: 34px;
  padding: 5px 10px;
  font: inherit;
  font-size: 12px;
  color: var(--color-primary);
  border: 1px solid transparent;
  border-radius: 6px;
  background: transparent;
  cursor: pointer;
}
.activity-refresh-button,
.activity-toolbar button[aria-pressed='true'] {
  border-color: var(--color-border);
  background: var(--color-surface, #fff);
}
.activity-refresh-button {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-weight: 600;
}
.activity-refresh-button:disabled {
  opacity: 0.54;
  cursor: wait;
}
.activity-toolbar button:hover,
.activity-refresh-button:hover:not(:disabled) {
  background: var(--color-subtle);
}
.activity-filters button {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  color: var(--color-muted);
}
.activity-filters button[aria-pressed='true'] {
  color: var(--color-primary);
  font-weight: 600;
}
.activity-page .activity-filters button[aria-pressed='true'] {
  background: var(--color-primary-fill);
  border-color: var(--color-primary-fill);
  color: var(--color-primary-contrast);
}
.activity-page
  .activity-filters
  button[aria-pressed='true']:not([data-filter='Needs attention'])
  span {
  color: var(--color-primary);
}
.activity-filters span {
  min-width: 18px;
  padding: 0 4px;
  border-radius: 3px;
  background: var(--color-subtle);
  text-align: center;
  font-size: 11px;
}
.activity-filters [data-filter='Needs attention'] span {
  color: var(--color-danger, #a23530);
  background: var(--color-danger-soft, #fcefed);
}
.activity-expansion button {
  font-weight: 600;
}
.activity-columns {
  display: grid;
  align-items: start;
  gap: 16px;
  min-width: 0;
}
.activity-table {
  min-width: 0;
  overflow: hidden;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface, #fff);
}
.activity-table :deep(.activity-request) {
  border: 0;
  border-radius: 0;
  overflow: visible;
  background: transparent;
}
.activity-table > :deep(.activity-request + .activity-request) {
  border-top: 6px solid var(--color-background);
}
.activity-table-heading > span:nth-child(2) {
  text-align: center;
}
.activity-table-heading {
  display: grid;
  grid-template-columns: minmax(0, 1fr) var(--activity-state-width) var(--activity-age-width) var(
      --activity-actions-width
    );
  min-height: 37px;
  align-items: center;
  padding: 6px var(--activity-row-padding);
  background: color-mix(in srgb, var(--color-background) 76%, var(--color-surface, #fff));
}
.activity-table-heading,
.activity-table-footer {
  color: var(--color-muted);
  font-size: 12px;
}
.activity-table-footer {
  display: flex;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding: 11px var(--activity-row-padding);
  border-top: 1px solid var(--color-border);
}
.activity-empty,
.activity-more,
.activity-table :deep(.activity-request > [role='status']) {
  margin: 0;
  padding: 16px;
  color: var(--color-muted);
  font-size: 13px;
}
.activity-splitter {
  display: none;
}
@media (min-width: 1001px) {
  .activity-splitter {
    display: grid;
    place-items: center;
    align-self: stretch;
    cursor: col-resize;
    touch-action: none;
    user-select: none;
    min-height: 3rem;
  }
  .activity-splitter::after {
    content: '';
    width: 3px;
    height: 3rem;
    border-radius: 2px;
    background: var(--color-border);
  }
  .activity-splitter:focus-visible::after,
  .activity-splitter:hover::after {
    background: currentColor;
  }
  .activity-columns.has-inspector {
    grid-template-columns: minmax(0, 1fr) 16px var(--activity-detail-width);
    column-gap: 0;
  }
}
@media (max-width: 640px) {
  .activity-queue {
    --activity-state-width: auto;
    --activity-age-width: 38px;
    --activity-actions-width: 22px;
    --activity-row-padding: 8px;
  }
  .activity-toolbar,
  .activity-filters,
  .activity-expansion {
    gap: 3px;
  }
  .activity-toolbar button {
    padding: 4px 6px;
    gap: 3px;
  }
  .activity-table-heading {
    grid-template-columns: minmax(0, 1fr) minmax(52px, 25%) var(--activity-age-width) var(
        --activity-actions-width
      );
  }
}
</style>

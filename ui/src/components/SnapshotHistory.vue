<script setup lang="ts">
import { resourceTitle } from '../resource-title'
import ResourceTitleEdit from './ResourceTitleEdit.vue'

import StatusGlyph from './StatusGlyph.vue'
import { ref, onMounted, onScopeDispose, computed, useId } from 'vue'
import Button from 'primevue/button'
import UiIcon from './UiIcon.vue'
import Message from 'primevue/message'
import { catalog, options, session, errorText, type Kind } from '../api'
import { field, text, phase } from '../resources'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  snapshotKind: 'TableSnapshot' | 'GraphSnapshot'
  parent?: Resource
  orphanedOnly?: boolean
  disabled?: boolean
}>()
const emit = defineEmits<{ select: [resource: Resource, kind: Kind]; changed: [] }>()
const rows = ref<Resource[]>([]),
  next = ref(''),
  loading = ref(false),
  error = ref(''),
  orphanCounts = ref<{ total: number; running: number; failed: number }>()
const controller = new AbortController()
const hintId = useId()
const hintOpen = ref(false)
const snapshotLabel = computed(() => (props.snapshotKind === 'TableSnapshot' ? 'Table' : 'Graph'))
const heading = computed(() =>
  props.orphanedOnly
    ? `${snapshotLabel.value} snapshots with a missing definition`
    : `${props.parent?.name || ''} snapshots`,
)
const refreshLabel = computed(() =>
  props.parent
    ? `Refresh ${props.parent.name} snapshots`
    : `Refresh ${snapshotLabel.value.toLowerCase()} snapshots`,
)
function updated(resource: Resource) {
  const index = rows.value.findIndex((row) => row.uid === resource.uid)
  if (index >= 0) rows.value[index] = resource
}
async function load(more = false) {
  if (loading.value) return
  loading.value = true
  error.value = ''
  try {
    const result = await catalog.listSnapshotHistory(
      {
        namespace: session.namespace,
        snapshotKind: props.snapshotKind,
        parentName: props.parent?.name || '',
        orphanedOnly: !!props.orphanedOnly,
        pageSize: 20,
        pageToken: more ? next.value : '',
      },
      options(controller.signal),
    )
    if (controller.signal.aborted) return
    rows.value = more
      ? [
          ...rows.value,
          ...result.resources.filter((r: Resource) => !rows.value.some((old) => old.uid === r.uid)),
        ]
      : result.resources
    next.value = result.nextPageToken
    if (props.orphanedOnly) {
      orphanCounts.value = {
        total: result.totalCount,
        running: result.runningCount,
        failed: result.failedCount,
      }
    }
    emit('changed')
  } catch (e) {
    if (!controller.signal.aborted) error.value = errorText(e)
  } finally {
    if (!controller.signal.aborted) loading.value = false
  }
}
function coverage(snapshot: Resource, range: 'completeFrom' | 'completeThrough') {
  return text(field(snapshot.spec, `coverage.${range}`))
}
function definition(snapshot: Resource) {
  const digest = text(
    field(
      snapshot.spec,
      props.snapshotKind === 'TableSnapshot'
        ? 'data.expectedTableDigest'
        : 'data.expectedGraphDigest',
    ),
  )
  if (props.orphanedOnly) return 'Original definition missing'
  if (!digest) return 'Definition pin unavailable'
  return props.parent?.status?.semanticDigest === digest
    ? 'Matches current definition content'
    : 'Earlier or different definition content'
}
onMounted(() => void load())
onScopeDispose(() => controller.abort())
</script>
<template>
  <section
    class="snapshot-history"
    :class="{ 'nested-history': parent }"
    :aria-label="heading"
    :aria-busy="loading"
  >
    <header v-if="orphanedOnly" class="history-heading">
      <h4>{{ snapshotLabel }} snapshots</h4>
      <p v-if="orphanCounts">
        {{ orphanCounts.total }} snapshots · {{ orphanCounts.running }} running ·
        {{ orphanCounts.failed }} failed
      </p>
    </header>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <p v-if="parent" v-show="hintOpen" :id="hintId" class="snapshot-hint">
      Snapshots may belong to an earlier resource with the same name. Definition labels compare the
      pinned content digest to the current definition. Resource identity is recorded separately.
    </p>
    <div class="history-scroll" tabindex="0" role="group" aria-label="Snapshot rows">
      <table>
        <thead>
          <tr>
            <th scope="col">Snapshot</th>
            <th scope="col">Status</th>
            <th scope="col">Coverage (UTC)</th>
            <th scope="col">Created</th>
            <th scope="col">
              <div class="definition-heading">
                <span>Definition</span>
                <Button
                  v-if="parent"
                  class="history-icon-button"
                  text
                  severity="secondary"
                  size="small"
                  aria-label="About snapshot definitions"
                  title="About snapshot definitions"
                  :aria-expanded="hintOpen"
                  :aria-controls="hintId"
                  @click="hintOpen = !hintOpen"
                >
                  <template #icon><UiIcon name="book" :size="16" /></template>
                </Button>
                <Button
                  class="history-icon-button history-refresh"
                  text
                  severity="secondary"
                  size="small"
                  :aria-label="refreshLabel"
                  :title="refreshLabel"
                  :loading="loading"
                  @click="load()"
                >
                  <template #icon><UiIcon name="refresh" :size="16" /></template>
                </Button>
              </div>
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="snapshot in rows" :key="snapshot.uid">
            <td>
              <div class="snapshot-name">
                <button
                  type="button"
                  class="resource-name"
                  :disabled="disabled"
                  @click="emit('select', snapshot, snapshotKind)"
                >
                  {{ resourceTitle(snapshotKind, snapshot) }}
                </button>
                <ResourceTitleEdit
                  :kind="snapshotKind"
                  :resource="snapshot"
                  :disabled="disabled"
                  @updated="updated"
                />
                <RouterLink
                  :to="{
                    path: `/data/${snapshotKind === 'TableSnapshot' ? 'table-snapshots' : 'graph-snapshots'}/${encodeURIComponent(snapshot.name)}`,
                    query: { uid: snapshot.uid },
                  }"
                  custom
                  v-slot="{ href, navigate }"
                >
                  <a
                    :href="disabled ? undefined : href"
                    :role="disabled ? 'link' : undefined"
                    aria-label="Open direct link"
                    :title="`Open direct link to ${snapshot.name}`"
                    :aria-disabled="disabled"
                    @click="!disabled && navigate($event)"
                  >
                    <UiIcon name="link" :size="13" />
                  </a> </RouterLink
                ><small
                  v-if="resourceTitle(snapshotKind, snapshot) !== snapshot.name"
                  class="muted"
                  >{{ snapshot.name }}</small
                >
              </div>
              <small v-if="orphanedOnly" class="snapshot-origin">
                {{
                  text(
                    field(
                      snapshot.spec,
                      snapshotKind === 'TableSnapshot' ? 'tableRef.name' : 'graphRef.name',
                    ),
                  )
                }}
              </small>
            </td>
            <td>
              <StatusGlyph :value="phase(snapshot)" />
            </td>
            <td class="snapshot-coverage">
              <span class="coverage-label">From</span>
              <time
                v-if="coverage(snapshot, 'completeFrom')"
                :datetime="coverage(snapshot, 'completeFrom')"
              >
                {{ coverage(snapshot, 'completeFrom') }}
              </time>
              <span v-else>Beginning</span>
              <span class="coverage-label">Through</span>
              <time
                v-if="coverage(snapshot, 'completeThrough')"
                :datetime="coverage(snapshot, 'completeThrough')"
              >
                {{ coverage(snapshot, 'completeThrough') }}
              </time>
              <span v-else>See table snapshot coverage</span>
            </td>
            <td>
              <time :datetime="snapshot.creationTimestamp" :title="snapshot.creationTimestamp">{{
                snapshot.creationTimestamp
                  ? new Date(snapshot.creationTimestamp).toLocaleString()
                  : 'Unavailable'
              }}</time>
            </td>
            <td>
              <StatusGlyph :value="definition(snapshot)" />
            </td>
          </tr>
          <tr v-if="!error && !rows.length">
            <td colspan="5" class="history-empty">
              <span v-if="loading" role="status">Loading snapshots…</span>
              <span v-else>No snapshots yet.</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <footer v-if="next" class="history-footer">
      <Button label="Load more snapshots" text :disabled="loading" @click="load(true)" />
    </footer>
  </section>
</template>
<style scoped>
.snapshot-history {
  display: grid;
  gap: 8px;
  min-width: 0;
  color: var(--color-text);
}
.history-heading {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 4px 16px;
}
.history-heading h4,
.history-heading p {
  margin: 0;
}
.history-heading p,
.snapshot-hint,
.snapshot-origin,
.history-empty {
  color: var(--color-muted);
  font-size: 12px;
}
.history-scroll {
  max-width: 100%;
  overflow: auto;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface);
}
.history-scroll:focus-visible {
  outline: 2px solid var(--color-info);
  outline-offset: 2px;
}
.nested-history {
  padding: 0 8px 8px;
}
table {
  width: 100%;
  min-width: 38rem;
  border-collapse: collapse;
  font-size: 13px;
}
th,
td {
  text-align: left;
  padding: 10px 12px;
  border-bottom: 1px solid var(--color-border);
  vertical-align: top;
  overflow-wrap: anywhere;
}
th {
  padding-block: 4px;
  vertical-align: middle;
  white-space: nowrap;
  color: var(--color-muted);
  background: var(--color-background);
  font-size: 12px;
}
tbody tr:last-child td {
  border-bottom: 0;
}
.definition-heading,
.snapshot-name {
  display: flex;
  align-items: center;
  gap: 4px;
}
.definition-heading {
  min-height: 32px;
}
.history-refresh {
  margin-inline-start: auto;
}
.history-icon-button {
  color: var(--color-muted);
}
.snapshot-name .resource-name {
  text-align: left;
  overflow-wrap: anywhere;
}
.snapshot-name a {
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 25px;
  height: 25px;
  border-radius: 5px;
  color: var(--color-muted);
}
.snapshot-name a[aria-disabled='true'] {
  cursor: default;
  opacity: 0.5;
}
.snapshot-name a:hover:not([aria-disabled='true']) {
  background: var(--color-subtle);
  color: var(--color-primary);
}
.snapshot-origin {
  display: block;
  margin-top: 3px;
}
.snapshot-coverage > span,
.snapshot-coverage time {
  display: block;
}
.coverage-label {
  color: var(--color-muted);
  font-size: 11px;
}
.coverage-label ~ .coverage-label {
  margin-top: 4px;
}
.snapshot-coverage time {
  font-variant-numeric: tabular-nums;
}
.snapshot-hint {
  margin: 0;
  padding: 8px 12px;
  border-radius: 6px;
  color: var(--color-info);
  background: var(--color-info-soft);
}
.history-footer {
  justify-self: start;
}
@media (pointer: coarse) {
  .history-icon-button,
  .snapshot-name a {
    min-width: 44px;
    min-height: 44px;
  }
}
</style>

<script setup lang="ts">
import { protectContextDraft } from '../context-drafts'
import { randomId } from '../random-id'
import { computed, ref, watch, onScopeDispose } from 'vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate, useRoute, useRouter } from 'vue-router'
import Message from 'primevue/message'
import { resourceApi, options, errorText, session } from '../api'
import { cloneObject } from '../object-draft'
import { object, field, text } from '../resources'
import type { JsonObject } from '@bufbuild/protobuf'
import Button from 'primevue/button'
import Dialog from 'primevue/dialog'
import ResourceList from '../components/ResourceList.vue'
import ResourceDetail from '../components/ResourceDetail.vue'
import DataForm from '../components/DataForm.vue'
import ConnectionsPanel from '../components/ConnectionsPanel.vue'
import ExternalTableForm from '../components/ExternalTableForm.vue'
import TableExplorer from '../components/TableExplorer.vue'
import GraphEditor from '../components/GraphEditor.vue'
import SnapshotHistory from '../components/SnapshotHistory.vue'
import SnapshotPreparation from '../components/SnapshotPreparation.vue'
import UiIcon from '../components/UiIcon.vue'
import type { Kind } from '../api'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const tabs: { kind: Kind; label: string; path: string }[] = [
  { kind: 'Table', label: 'Tables', path: 'tables' },
  { kind: 'TableSnapshot', label: 'Table snapshots', path: 'table-snapshots' },
  { kind: 'Graph', label: 'Graphs', path: 'graphs' },
  { kind: 'GraphSnapshot', label: 'Graph snapshots', path: 'graph-snapshots' },
]
const mainTabs = tabs.filter((item) => item.kind === 'Table' || item.kind === 'Graph')
const route = useRoute(),
  router = useRouter()
const tab = ref(tabs[0]!),
  selected = ref<Resource>(),
  creating = ref(false),
  revision = ref(0)
const connectionsOpen = ref(false),
  orphanHistory = ref(false),
  preparationVisible = ref(false)
const graphSaving = ref(false),
  dirty = ref(false),
  graphSession = ref(0)
const initialGraphTables = ref<Resource[]>([]),
  initialSnapshotTable = ref<Resource>()
const initialCoverage = ref<JsonObject>(),
  replacementName = ref(''),
  preparedSnapshot = ref<Resource>()
const graphHasTables = ref<boolean>()
const routeError = ref('')
const routePending = ref(false)
let routeController = new AbortController()
let savedNavigation = false
const snapshotTab = computed(
  () => tab.value.kind === 'TableSnapshot' || tab.value.kind === 'GraphSnapshot',
)
const graphWorkspace = computed(
  () => tab.value.kind === 'Graph' && (creating.value || !!selected.value),
)
function location(path: string, name?: string, query: Record<string, string> = {}) {
  return { path: `/data/${path}${name ? '/' + encodeURIComponent(name) : ''}`, query }
}
function go(path: string, name?: string, query: Record<string, string> = {}) {
  void router.push(location(path, name, query))
}
function backToDefinitions() {
  go(tab.value.kind === 'TableSnapshot' ? 'tables' : 'graphs')
}
function inspect(resource: Resource, kind?: Kind) {
  const target = tabs.find((item) => item.kind === (kind || tab.value.kind))
  if (target) go(target.path, resource.name, { uid: resource.uid })
}
function createTableSnapshot() {
  if (selected.value && tab.value.kind === 'Table')
    go('table-snapshots', undefined, {
      create: '1',
      table: selected.value.name,
      tableUid: selected.value.uid,
    })
}
function openConnections() {
  go('connections')
}
function createResource() {
  go(connectionsOpen.value ? 'connections' : tab.value.path, undefined, { create: '1' })
}
function addGraph() {
  go(
    'graphs',
    undefined,
    selected.value
      ? { create: '1', table: selected.value.name, tableUid: selected.value.uid }
      : { create: '1' },
  )
}
function closeGraph() {
  go('graphs')
}
const creationVisible = computed({
  get: () => creating.value,
  set: (visible: boolean) => {
    if (!visible) go(tab.value.path)
  },
})
function usePreparedSnapshot(resource: Resource) {
  preparedSnapshot.value = resource
  preparationVisible.value = false
}
function finishImport() {
  revision.value++
  dirty.value = false
  savedNavigation = true
  void router.replace(location('tables')).finally(() => {
    savedNavigation = false
  })
}
function saved(r: Resource) {
  dirty.value = false
  revision.value++
  savedNavigation = true
  void router.replace(location(tab.value.path, r.name, { uid: r.uid })).finally(() => {
    savedNavigation = false
  })
}
function mayNavigate() {
  if (savedNavigation) return true
  if (graphSaving.value) return false
  return !(dirty.value || creating.value) || window.confirm('Discard unsaved definition changes?')
}
onBeforeRouteLeave(mayNavigate)
onBeforeRouteUpdate((to, from) => to.fullPath === from.fullPath || mayNavigate())
onScopeDispose(() => routeController.abort())
watch(
  () => route.fullPath,
  async () => {
    routeController.abort()
    const current = (routeController = new AbortController())
    graphHasTables.value = undefined
    routeError.value = ''
    routePending.value = false
    selected.value = undefined
    dirty.value = false
    creating.value = false
    initialGraphTables.value = []
    initialSnapshotTable.value = undefined
    initialCoverage.value = undefined
    replacementName.value = ''
    orphanHistory.value = false
    const legacyKind = tabs.find((item) => item.kind === route.query.kind)
    if (!route.params.collection && legacyKind) {
      const name = typeof route.query.name === 'string' ? route.query.name : undefined
      const query: Record<string, string> = {}
      if (typeof route.query.uid === 'string') query.uid = route.query.uid
      if (typeof route.query.replacement === 'string') query.replacement = route.query.replacement
      void router.replace(location(legacyKind.path, name, query))
      return
    }
    if (!route.params.collection) {
      void router.replace(location('tables'))
      return
    }
    const collection =
      typeof route.params.collection === 'string' ? route.params.collection : 'tables'
    connectionsOpen.value = collection === 'connections'
    const target = tabs.find((item) => item.path === collection)
    if (target) tab.value = target
    if (!target) return
    const name = typeof route.params.resourceName === 'string' ? route.params.resourceName : ''
    const replacement =
      target.kind === 'TableSnapshot' && typeof route.query.replacement === 'string'
        ? route.query.replacement
        : ''
    routePending.value = !!(name || replacement || route.query.table)
    try {
      if (
        target.kind === 'Graph' &&
        (!name || route.query.create === '1') &&
        !(route.query.create === '1' && typeof route.query.table === 'string')
      ) {
        const page = await resourceApi.Table.list(
          { namespace: session.namespace, pageSize: 1 },
          options(current.signal),
        )
        if (current.signal.aborted) return
        graphHasTables.value = page.resources.length > 0
        if (route.query.create === '1' && !graphHasTables.value) return
      }
      if (replacement) {
        const found = await resourceApi.TableSnapshot.get(
          { namespace: session.namespace, name: replacement },
          options(current.signal),
        )
        if (typeof route.query.uid === 'string' && route.query.uid !== found.uid)
          throw new Error(
            'This resource was replaced. Select its current identity from the resource list.',
          )
        const table = await resourceApi.Table.get(
          { namespace: session.namespace, name: text(field(found.spec, 'data.tableRef.name')) },
          options(current.signal),
        )
        if (current.signal.aborted) return
        replacementName.value = table.name.slice(0, 40) + '-replacement-' + randomId().slice(0, 6)
        initialSnapshotTable.value = table
        initialCoverage.value = cloneObject(object(field(found.spec, 'data.coverage')))
        creating.value = true
      } else if (route.query.create === '1') {
        if (typeof route.query.table === 'string') {
          const table = await resourceApi.Table.get(
            { namespace: session.namespace, name: route.query.table },
            options(current.signal),
          )
          if (current.signal.aborted) return
          if (typeof route.query.tableUid === 'string' && table.uid !== route.query.tableUid)
            throw new Error(
              'This table was replaced. Select its current identity from the resource list.',
            )
          if (target.kind === 'Graph') initialGraphTables.value = [table]
          if (target.kind === 'TableSnapshot') initialSnapshotTable.value = table
        }
        creating.value = true
        if (target.kind === 'Graph') graphSession.value++
      } else if (name) {
        const found = await resourceApi[target.kind].get(
          { namespace: session.namespace, name },
          options(current.signal),
        )
        if (current.signal.aborted) return
        if (typeof route.query.uid === 'string' && route.query.uid !== found.uid)
          throw new Error(
            'This resource was replaced. Select its current identity from the resource list.',
          )
        if (typeof route.query.uid !== 'string') {
          await router.replace(location(target.path, found.name, { uid: found.uid }))
          return
        }
        selected.value = found
        if (target.kind === 'Graph') graphSession.value++
      }
    } catch (e) {
      if (!current.signal.aborted) routeError.value = errorText(e)
    } finally {
      if (!current.signal.aborted) routePending.value = false
    }
  },
  { immediate: true, flush: 'post' },
)
protectContextDraft(() => dirty.value || graphSaving.value || creating.value)
</script>
<template>
  <Message v-if="preparedSnapshot" severity="success" role="status"
    >Preparation accepted. It continues after this page closes.
    <RouterLink
      :to="{
        path: '/activity',
        query: { preparation: preparedSnapshot.name, uid: preparedSnapshot.uid },
      }"
      >Inspect {{ preparedSnapshot.name }}</RouterLink
    ></Message
  >
  <template v-if="graphWorkspace">
    <GraphEditor
      :key="graphSession"
      :graph="creating ? undefined : selected"
      :initial-tables="initialGraphTables"
      full-page
      @close="closeGraph"
      @saved="saved"
      @dirty="dirty = $event"
      @busy="graphSaving = $event"
    >
      <template v-if="selected && !creating" #actions>
        <Button
          label="Prepare training data"
          size="small"
          outlined
          :disabled="dirty || graphSaving"
          @click="preparationVisible = true"
        />
      </template>
    </GraphEditor>
  </template>
  <TableExplorer
    v-else-if="selected && tab.kind === 'Table'"
    :key="selected.uid"
    :resource="selected"
    @updated="selected = $event"
    @dirty="dirty = $event"
    @busy="graphSaving = $event"
    @close="go('tables')"
    @add-graph="addGraph"
    @create-snapshot="createTableSnapshot"
  />
  <p v-else-if="routePending" class="muted" role="status">Loading {{ tab.kind.toLowerCase() }}…</p>
  <template v-else>
    <Message v-if="routeError" severity="error" role="alert">{{ routeError }}</Message>
    <div class="page-heading data-heading">
      <div>
        <p class="data-crumb">Data</p>
        <h1>{{ connectionsOpen ? 'Connections' : tab.label }}</h1>
        <p v-if="connectionsOpen">Manage the source connections for your tables.</p>
        <p v-else-if="tab.kind === 'Table'">
          Define the schema, keys, and feature time for your data.
        </p>
        <p v-else-if="tab.kind === 'Graph'">Connect your tables into a training graph.</p>
      </div>
      <Button
        v-if="!connectionsOpen || route.query.create !== '1'"
        :label="connectionsOpen ? 'Create connection' : 'Create ' + tab.kind"
        :disabled="dirty || (!connectionsOpen && tab.kind === 'Graph' && !graphHasTables)"
        @click="createResource"
      >
        <template #icon><UiIcon name="plus" /></template>
      </Button>
    </div>
    <p v-if="!connectionsOpen && tab.kind === 'Graph' && graphHasTables === false" class="muted">
      Create a table before creating a graph.
    </p>
    <div class="section-tabs" role="group" aria-label="Data resources">
      <Button
        label="Connections"
        :aria-pressed="connectionsOpen"
        :severity="connectionsOpen ? 'primary' : 'secondary'"
        :outlined="!connectionsOpen"
        :disabled="dirty"
        @click="openConnections"
      />
      <Button
        v-for="item in mainTabs"
        :key="item.kind"
        :disabled="dirty"
        :label="item.label"
        :severity="!connectionsOpen && tab.kind === item.kind ? 'primary' : 'secondary'"
        :outlined="connectionsOpen || tab.kind !== item.kind"
        :aria-pressed="!connectionsOpen && tab.kind === item.kind"
        @click="go(item.path)"
      />
    </div>
    <ConnectionsPanel v-if="connectionsOpen" />
    <template v-else>
      <div class="actions">
        <Button
          v-if="snapshotTab"
          label="← Back to definitions"
          text
          @click="backToDefinitions"
        /><Button
          label="Snapshots with missing definitions"
          text
          severity="secondary"
          :disabled="dirty"
          @click="orphanHistory = !orphanHistory"
          :aria-expanded="orphanHistory"
        />
      </div>
      <section v-if="orphanHistory" class="panel stack" aria-label="Orphan snapshot histories">
        <p>
          These snapshots remain inspectable even when their original Table or Graph no longer
          exists.
        </p>
        <SnapshotHistory
          snapshot-kind="TableSnapshot"
          orphaned-only
          :disabled="dirty"
          @select="inspect"
        /><SnapshotHistory
          snapshot-kind="GraphSnapshot"
          orphaned-only
          :disabled="dirty"
          @select="inspect"
        />
      </section>
      <div class="stack">
        <ResourceList
          v-if="!snapshotTab"
          :kind="tab.kind"
          :title="tab.label"
          :revision="revision"
          :disabled="dirty"
          @select="inspect"
        >
          <template v-if="tab.kind === 'Table'" #before="{ hasRows }">
            <Button label="Add graph" :disabled="dirty || !hasRows" @click="addGraph" />
          </template>
        </ResourceList>
        <ResourceDetail
          v-if="selected"
          :resource="selected"
          :kind="tab.kind"
          @updated="selected = $event"
          @close="go(tab.path)"
        />
      </div>
      <div class="next-step">
        <span>Ready graph definitions provide the schema for prediction queries.</span
        ><RouterLink to="/queries/new">Write a query →</RouterLink>
      </div>
      <Dialog
        v-if="tab.kind !== 'Graph'"
        v-model:visible="creationVisible"
        modal
        :header="'Create ' + tab.kind"
        class="review-workspace"
        :closable="!graphSaving"
        :close-on-escape="!graphSaving"
        ><ExternalTableForm
          v-if="creating && tab.kind === 'Table'"
          @saved="saved"
          @imported="finishImport"
          @busy="graphSaving = $event" />
        <DataForm
          v-else-if="creating && (tab.kind === 'TableSnapshot' || tab.kind === 'GraphSnapshot')"
          :kind="tab.kind"
          :initial-table="initialSnapshotTable"
          :initial-coverage="initialCoverage"
          :initial-name="replacementName || undefined"
          footer-target="#create-definition-actions"
          @saved="saved" /><template #footer
          ><div id="create-definition-actions" class="actions" /></template
      ></Dialog>
    </template>
  </template>
  <Dialog
    v-model:visible="preparationVisible"
    modal
    header="Prepare training data"
    class="review-workspace"
    ><SnapshotPreparation
      v-if="preparationVisible"
      :graph-name="tab.kind === 'Graph' ? selected?.name : undefined"
      @created="usePreparedSnapshot"
  /></Dialog>
</template>

<style scoped>
.data-heading .data-crumb {
  margin: 0 0 10px;
  color: var(--color-muted);
  font-size: 12px;
}

.data-heading h1 {
  margin-bottom: 6px;
}

@media (max-width: 700px) {
  /* The same collections are available in the workspace menu. */
  .section-tabs {
    display: none;
  }
}
</style>

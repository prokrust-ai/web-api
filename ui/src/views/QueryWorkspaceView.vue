<script setup lang="ts">
import { computed, onScopeDispose, provide, ref, watch } from 'vue'
import { onBeforeRouteUpdate, useRoute, useRouter } from 'vue-router'
import { hasContextDraft } from '../context-drafts'
import Button from 'primevue/button'
import Message from 'primevue/message'
import StatusGlyph from '../components/StatusGlyph.vue'
import UiIcon from '../components/UiIcon.vue'
import { errorText, options, resourceApi, session, type Kind } from '../api'
import { Code, ConnectError } from '@connectrpc/connect'
import { queryContextKey, queryKinds, type QueryContext } from '../query-context'
import { forgetQuery } from '../recent-queries'
import { queryResources } from '../query-lineage'
import QueryHistoryItems from '../components/QueryHistoryItems.vue'
import ResourceTitleEdit from '../components/ResourceTitleEdit.vue'
import RefreshButton from '../components/RefreshButton.vue'
import { resourceTitle } from '../resource-title'
import { queryHistory, queryLanding } from '../query-history'
import { queryDefinitionLocation, queryResourceLocation } from '../query-resource-navigation'
import { phase, ready } from '../resources'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const route = useRoute(),
  router = useRouter()
const query = ref<Resource>(),
  loading = ref(false),
  error = ref('')
const resources = ref<Partial<Record<Kind, Resource[]>>>({})
const errors = ref<Partial<Record<Kind, string>>>({})
const queryPhase = computed(() => (query.value ? phase(query.value) : ''))
const rows = computed(() =>
  query.value
    ? { ...queryResources(query.value, resources.value), PredictionQuery: [query.value] }
    : {},
)
onBeforeRouteUpdate((to, from) => {
  // A departing child owns its leave guard; confirm here only when reused.
  if (to.matched.at(-1) !== from.matched.at(-1)) return true
  const changesIdentity =
    to.params.queryName !== route.params.queryName || to.query.queryUid !== route.query.queryUid
  return (
    !changesIdentity ||
    !hasContextDraft() ||
    window.confirm('Switch query? Unsaved changes will be lost.')
  )
})
let controller = new AbortController()
let pending: Promise<void> | undefined
function location(tab: string, params: Record<string, string> = {}) {
  return {
    path: `/queries/${encodeURIComponent(String(route.params.queryName))}/${tab}`,
    query: { queryUid: query.value?.uid || '', ...params },
  }
}
async function refresh() {
  if (pending) return pending
  const current = controller
  loading.value = true
  pending = Promise.all(
    queryKinds
      .filter((k) => k !== 'PredictionQuery')
      .map(async (kind) => {
        try {
          const found: Resource[] = []
          let pageToken = ''
          do {
            const result = await resourceApi[kind].list(
              { namespace: session.namespace, pageSize: 100, pageToken },
              options(current.signal),
            )
            found.push(...result.resources)
            pageToken = result.nextPageToken
          } while (pageToken && !current.signal.aborted)
          if (!current.signal.aborted) {
            resources.value[kind] = found
            delete errors.value[kind]
          }
        } catch (e) {
          if (!current.signal.aborted) {
            resources.value[kind] = []
            errors.value[kind] = errorText(e)
          }
        }
      }),
  )
    .then(() => {})
    .finally(() => {
      if (current === controller) {
        loading.value = false
        pending = undefined
      }
    })
  return pending
}
const context: QueryContext = {
  query,
  rows,
  errors,
  loading,
  refresh,
  location,
  update: (r) => {
    if (query.value?.uid === r.uid && query.value.namespace === r.namespace) query.value = r
  },
  updateResource: (kind, r) => {
    const list = resources.value[kind]
    const index = list?.findIndex((row) => row.uid === r.uid && row.namespace === r.namespace)
    if (list && index !== undefined && index >= 0) list[index] = r
  },
}
provide(queryContextKey, context)
const history = computed(() => queryHistory(rows.value))
const small = window.matchMedia('(max-width: 960px)')
const showHistory = ref(!small.matches)
const resetHistory = () => {
  showHistory.value = !small.matches
}
small.addEventListener('change', resetHistory)
onScopeDispose(() => small.removeEventListener('change', resetHistory))
watch(
  () => route.fullPath,
  () => {
    if (small.matches) showHistory.value = false
  },
)
const isLanding = computed(() => route.name === 'query-workspace')
watch(
  [isLanding, query, loading],
  ([landing, current, busy]) => {
    if (!landing || !current || busy || current.uid !== route.query.queryUid) return
    const item = queryLanding(history.value)
    const target =
      item && !current.deletionTimestamp
        ? queryResourceLocation(item.kind, item.resource, context)
        : queryDefinitionLocation(current)
    void router.replace({ ...target, hash: route.hash })
  },
  { flush: 'post' },
)
function isList(tab: string) {
  return (
    route.path === location(tab).path &&
    !route.query.create &&
    !route.query.run &&
    !route.query.name
  )
}
const activity = computed(() => {
  // A nested trial has its own activity even when not listed in the rail.
  const item = (['TrainingRun', 'TrainingStudy', 'PredictionRun', 'InferenceEndpoint'] as const)
    .map((kind) => ({
      kind,
      resource: context.rows.value[kind]?.find((resource) => resource.uid === route.query.uid),
    }))
    .find((item) => item.resource)
  if (!item?.resource) return '/activity'
  return {
    path: '/activity',
    query: {
      inspectKind: item.kind,
      inspectName: item.resource.name,
      inspectUid: item.resource.uid,
      inspectNamespace: item.resource.namespace,
    },
  }
})

watch(
  [() => route.params.queryName, () => route.query.queryUid, () => session.epoch],
  async ([name, uid]) => {
    controller.abort()
    controller = new AbortController()
    const current = controller
    pending = undefined
    query.value = undefined
    resources.value = {}
    errors.value = {}
    error.value = ''
    try {
      const r = await resourceApi.PredictionQuery.get(
        { namespace: session.namespace, name: String(name) },
        options(current.signal),
      )
      if (current.signal.aborted) return
      if (uid && r.uid !== uid) {
        if (typeof uid === 'string') forgetQuery(uid)
        throw new Error('This query was replaced. Return to Queries and select the current query.')
      }
      if (!uid) {
        await router.replace({
          path: route.path,
          query: { ...route.query, queryUid: r.uid },
          hash: route.hash,
        })
        return
      }
      query.value = r
      session.query = r.name
      if (r.deletionTimestamp) forgetQuery(r.uid)
      await refresh()
    } catch (e) {
      if (current.signal.aborted) return
      if (
        typeof uid === 'string' &&
        [Code.NotFound, Code.PermissionDenied].includes(ConnectError.from(e).code)
      )
        forgetQuery(uid)
      error.value = errorText(e)
    }
  },
  { immediate: true },
)
onScopeDispose(() => controller.abort())
</script>
<template>
  <header class="workspace-bar">
    <div class="workspace-title">
      <RouterLink to="/queries" aria-label="Back to all queries">Queries</RouterLink>
      <template v-if="query">
        <span aria-hidden="true">/</span>
        <h1 :title="query.name">{{ resourceTitle('PredictionQuery', query, rows) }}</h1>
        <ResourceTitleEdit kind="PredictionQuery" :resource="query" @updated="context.update" />
        <StatusGlyph
          :value="queryPhase"
          :severity="queryPhase === 'Ready' ? 'success' : 'secondary'"
        />
      </template>
    </div>
    <div v-if="query" class="workspace-actions">
      <button
        type="button"
        class="history-toggle"
        :aria-expanded="showHistory"
        aria-controls="query-history"
        @click="showHistory = !showHistory"
      >
        <UiIcon name="clock" /> History <UiIcon :name="showHistory ? 'down' : 'chevron'" />
      </button>
      <RouterLink :to="location('definition')"><UiIcon name="query" /> Definition</RouterLink>
      <RouterLink :to="activity" aria-label="Open activity"
        ><UiIcon name="activity" /> Activity</RouterLink
      >
      <Button
        v-if="
          route.path !== location('definition').path &&
          !(route.path === location('runs').path && route.query.create === '1')
        "
        label="New training"
        size="small"
        :disabled="!ready(query)"
        @click="router.push(location('runs', { create: '1' }))"
      >
        <template #icon><UiIcon name="plus" /></template>
      </Button>
    </div>
  </header>
  <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
  <div v-else-if="query" class="workspace-layout" :class="{ collapsed: !showHistory }">
    <nav
      v-show="showHistory"
      id="query-history"
      aria-label="Query navigation"
      :aria-busy="loading"
      class="query-history"
    >
      <div class="history-bar">
        <strong>History</strong>
        <RefreshButton
          label="Refresh history"
          text
          size="small"
          :loading="loading"
          @click="refresh"
        />
      </div>
      <div v-for="group in history" :key="group.tab" class="history-group">
        <RouterLink
          class="group-title"
          :class="{ 'router-link-active': route.path.startsWith(location(group.tab).path) }"
          :to="location(group.tab)"
          :aria-label="group.label"
        >
          {{ group.label }} <span>{{ group.items.length }}</span><UiIcon name="chevron" />
        </RouterLink>
        <QueryHistoryItems v-if="!isList(group.tab)" :items="group.items" />
      </div>
    </nav>
    <div class="workspace-content">
      <Message v-if="Object.keys(errors).length" severity="warn" role="status">
        Some history is unavailable ({{ Object.keys(errors).join(', ') }}).
        <button type="button" class="resource-name" :disabled="loading" @click="refresh">
          Retry
        </button>
      </Message>
      <p v-if="isLanding" role="status">Opening query history…</p>
      <RouterView v-else :key="query.uid" />
    </div>
  </div>
  <p v-else role="status">Opening query…</p>
</template>
<style scoped>
.workspace-bar,
.workspace-title,
.workspace-actions,
.workspace-bar a,
.history-toggle,
.history-bar,
.group-title {
  display: flex;
  align-items: center;
  gap: 0.45rem;
}
.workspace-bar,
.workspace-title,
.workspace-actions {
  flex-wrap: wrap;
  min-width: 0;
}
.workspace-bar {
  justify-content: space-between;
  gap: 0.8rem 1rem;
  margin-bottom: 1.2rem;
}
.workspace-title {
  color: var(--color-muted);
  font-size: 0.9rem;
}
.workspace-title h1 {
  margin: 0;
  font-size: 1.35rem;
  letter-spacing: -0.02em;
  color: var(--color-text);
  overflow-wrap: anywhere;
}
.workspace-actions {
  gap: 0.45rem 1rem;
  font-size: 0.86rem;
  font-weight: 550;
}
.history-toggle {
  appearance: none;
  background: none;
  border: 0;
  padding: 0;
  cursor: pointer;
  font: inherit;
}
.workspace-bar a,
.history-toggle {
  color: var(--color-muted);
  min-height: 2.25rem;
  text-decoration: none;
}
.workspace-bar a:hover,
.workspace-bar a.router-link-exact-active,
.history-toggle:hover,
.history-toggle[aria-expanded='true'] {
  color: var(--color-primary);
}
.workspace-layout {
  display: grid;
  align-items: start;
  grid-template-columns: minmax(176px, min(18vw, 228px)) minmax(0, 1fr);
  gap: 1.3rem;
}
.workspace-layout.collapsed {
  grid-template-columns: minmax(0, 1fr);
}
.workspace-content {
  min-width: 0;
}
.query-history {
  min-width: 0;
  position: sticky;
  top: 1rem;
  max-height: calc(100dvh - 2rem);
  overflow: auto;
  padding: 0.4rem;
  background: var(--color-surface);
  border-radius: 10px;
  border: 1px solid var(--color-border);
}
.history-bar {
  padding: 0 0.5rem;
  justify-content: space-between;
  font-size: 0.95rem;
}
.history-group {
  border-top: 1px solid var(--color-border);
  padding-block: 0.25rem;
}
.group-title {
  padding: 0.65rem 0.5rem;
  color: var(--color-muted);
  line-height: 1;
  text-decoration: none;
  font-size: 0.78rem;
  font-weight: 650;
  letter-spacing: 0.02em;
}
.group-title span {
  margin-left: auto;
  font-variant-numeric: tabular-nums;
}
.group-title:hover,
.group-title.router-link-active {
  color: var(--color-primary);
}
@media (max-width: 960px) {
  .workspace-layout {
    grid-template-columns: minmax(0, 1fr);
  }
  .query-history {
    position: static;
    max-height: 55dvh;
  }
  .workspace-actions {
    gap: 0.5rem 0.85rem;
  }
}
@media (max-width: 460px) {
  .workspace-actions {
    gap: 0.5rem;
    justify-content: space-between;
    width: 100%;
  }
  .workspace-actions a svg,
  .history-toggle svg:first-child {
    display: none;
  }
}
</style>

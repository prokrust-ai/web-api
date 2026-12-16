<script setup lang="ts">
import SectionNavigation, { sectionMenuKey } from '../components/SectionNavigation.vue'
import { computed, inject, onScopeDispose, provide, ref, watch } from 'vue'
import { onBeforeRouteUpdate, useRoute, useRouter } from 'vue-router'
import { hasContextDraft } from '../context-drafts'
import Message from 'primevue/message'
import StatusGlyph from '../components/StatusGlyph.vue'
import { errorText, options, resourceApi, session, type Kind } from '../api'
import { Code, ConnectError } from '@connectrpc/connect'
import { queryContextKey, queryKinds, type QueryContext } from '../query-context'
import { forgetQuery } from '../recent-queries'
import { queryResources } from '../query-lineage'
import ResourceTitleEdit from '../components/ResourceTitleEdit.vue'
import RefreshButton from '../components/RefreshButton.vue'
import { resourceTitle } from '../resource-title'
import { queryHistory, queryLanding } from '../query-history'
import { queryDefinitionLocation, queryResourceLocation } from '../query-resource-navigation'
import { phase } from '../resources'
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
const menu = inject(sectionMenuKey, undefined)
const compact = computed(() => !!(menu?.mobile.value && query.value))
const actionsOpen = ref(false)
const actionsButton = ref<HTMLButtonElement>()
function closeActions() {
  if (!actionsOpen.value) return
  actionsOpen.value = false
  actionsButton.value?.focus({ preventScroll: true })
}
watch([compact, () => route.fullPath], () => {
  actionsOpen.value = false
})
const queryTitle = computed(() =>
  query.value ? resourceTitle('PredictionQuery', query.value, rows.value) : '',
)
const context: QueryContext = {
  query,
  compact,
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
const missing = computed(() => Object.keys(errors.value))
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
const currentGroup = computed(() =>
  history.value.find(({ tab }) => {
    const path = location(tab).path
    return route.path === path || route.path.startsWith(path + '/')
  }),
)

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
  <header @keydown.esc="closeActions">
    <nav v-if="compact" aria-label="Query breadcrumb" class="result-trail">
      <h1>
        <RouterLink
          :to="route.params.resourceName && currentGroup ? location(currentGroup.tab) : '/queries'"
          :title="
            route.params.resourceName && currentGroup
              ? currentGroup.label + ' · ' + queryTitle
              : 'All queries'
          "
          >{{ queryTitle }}</RouterLink
        >
      </h1>
      <span aria-hidden="true">/</span>
      <div id="query-result-title"></div>
      <div id="query-list-create"></div>
      <button
        ref="actionsButton"
        type="button"
        :aria-expanded="actionsOpen"
        aria-controls="query-actions"
        @click="actionsOpen = !actionsOpen"
      >
        Actions
      </button>
    </nav>
    <div
      id="query-actions"
      v-show="!compact || actionsOpen"
      class="workspace-bar"
      :class="{ 'result-actions': compact }"
    >
      <div id="query-result-actions"></div>
      <div class="query-title">
        <RouterLink v-if="!compact" to="/queries" aria-label="Back to all queries"
          >Queries</RouterLink
        >
        <template v-if="query">
          <template v-if="compact">
            <small>Query · {{ queryPhase }}</small>
            <strong>{{ queryTitle }}</strong>
          </template>
          <template v-else>
            <span aria-hidden="true">/</span>
            <h1 :title="query.name">{{ queryTitle }}</h1>
          </template>
          <ResourceTitleEdit
            kind="PredictionQuery"
            :resource="query"
            :show-label="compact"
            @updated="context.update"
          />
          <StatusGlyph
            v-if="!compact"
            :value="queryPhase"
            :severity="queryPhase === 'Ready' ? 'success' : 'secondary'"
          />
        </template>
      </div>
      <div v-if="query" class="workspace-actions">
        <RefreshButton label="Refresh history" show-label :loading="loading" @click="refresh" />
        <div id="query-create"></div>
      </div>
    </div>
  </header>
  <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
  <template v-else-if="query">
    <SectionNavigation :title="queryTitle">
      <nav class="query-tabs query-sections" aria-label="Query navigation" :aria-busy="loading">
        <RouterLink
          v-for="group in history"
          :key="group.tab"
          :to="location(group.tab)"
          :class="{ 'router-link-active': currentGroup?.tab === group.tab }"
          :aria-current="currentGroup?.tab === group.tab ? 'page' : undefined"
          :aria-label="group.label"
        >
          {{ group.label }}
          <span v-if="!missing.length" class="section-count">{{ group.items.length }}</span>
        </RouterLink>
        <RouterLink :to="location('definition')">Definition</RouterLink>
      </nav>
    </SectionNavigation>
    <Message v-if="missing.length" severity="warn" role="status">
      Some history is unavailable ({{ missing.join(', ') }}).
      <button type="button" class="resource-name" :disabled="loading" @click="refresh">
        Retry
      </button>
    </Message>
    <p v-if="isLanding" role="status">Opening query history…</p>
    <RouterView v-else :key="query.uid" />
  </template>
  <p v-else role="status">Opening query…</p>
</template>
<style scoped>
#query-result-actions:empty {
  display: none;
}
.result-trail {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  margin-top: -0.6rem;
  min-width: 0;
  color: var(--color-muted);
}
.result-trail h1,
.result-trail :deep(h2) {
  margin: 0;
  font-size: 0.95rem;
  line-height: 44px;
  letter-spacing: normal;
  white-space: nowrap;
}
.result-trail h1 {
  min-width: 0;
  font-weight: 500;
}
.result-trail:has(#query-result-title:empty) > span {
  display: none;
}
.result-trail:has(#query-result-title:not(:empty)) h1 {
  max-width: 32%;
}
.result-trail h1 a,
.result-trail :deep(h2) {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  text-decoration: none;
}
.result-trail h1 a {
  color: var(--color-muted);
}
#query-result-title {
  flex: 1;
  min-width: 0;
  color: var(--color-text);
}
#query-list-create:empty {
  display: none;
}
#query-list-create {
  flex: none;
  white-space: nowrap;
}
.result-trail button {
  flex: none;
  font: inherit;
  font-size: 0.9rem;
  font-weight: 600;
  padding: 0;
  min-height: 44px;
  color: var(--color-primary);
  background: transparent;
  border: 0;
  cursor: pointer;
}
.result-trail button[aria-expanded='true'] {
  text-decoration: underline;
  text-underline-offset: 4px;
}
.workspace-bar,
.query-title,
.workspace-actions,
.query-sections a {
  display: flex;
  align-items: center;
  gap: 0.45rem;
}
.workspace-bar {
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 0.5rem 1rem;
  margin-bottom: 0.65rem;
}
.workspace-bar:has(#query-create:empty) {
  flex-wrap: nowrap;
}
.query-title {
  min-width: 0;
  color: var(--color-muted);
  font-size: 0.9rem;
}
.query-title h1 {
  margin: 0;
  font-size: 1.35rem;
  letter-spacing: -0.02em;
  color: var(--color-text);
  overflow-wrap: anywhere;
}
.query-title a {
  color: inherit;
  text-decoration: none;
}
.query-title a:hover,
.query-sections a:hover {
  color: var(--color-primary);
}
.workspace-actions {
  margin-inline-start: auto;
}
#query-create:empty {
  display: none;
}
.query-sections {
  flex-wrap: wrap;
  overflow: visible;
  gap: 0 clamp(1rem, 2.4vw, 2rem);
  font-size: 0.9rem;
}
.query-sections a {
  text-decoration: none;
  min-height: 44px;
}
.section-count {
  padding: 0.1rem 0.38rem;
  border-radius: 1rem;
  background: var(--color-subtle);
  font-size: 0.75rem;
  font-variant-numeric: tabular-nums;
}
.router-link-active .section-count {
  background: color-mix(in srgb, var(--color-primary) 14%, transparent);
}
@media (max-width: 700px) {
  .workspace-bar {
    margin-bottom: 1rem;
  }
  .workspace-bar.result-actions {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    justify-items: start;
    gap: 0.4rem;
    padding: 1rem;
    border: 1px solid var(--color-border);
    border-radius: 8px;
    background: var(--color-surface);
    overflow-wrap: anywhere;
  }
  .result-actions .query-title,
  .result-actions .workspace-actions {
    display: contents;
  }
  .result-actions #query-result-actions {
    grid-column: 1 / -1;
    width: 100%;
    padding-bottom: 0.5rem;
    margin-bottom: 0.4rem;
    border-bottom: 1px solid var(--color-border);
  }
  .result-actions .query-title small,
  .result-actions .query-title strong,
  .result-actions #query-create {
    grid-column: 1 / -1;
  }
  .result-actions .query-title small {
    color: var(--color-muted);
  }
  .result-actions .query-title strong {
    color: var(--color-text);
    font-size: 1rem;
  }
  .result-actions :deep(.p-button-text) {
    font-size: 0.9rem;
    padding: 0.5rem 0;
    min-height: 40px;
    text-align: left;
  }
}
</style>

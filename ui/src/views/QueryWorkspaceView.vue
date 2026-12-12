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
import { queryContextKey, queryKinds } from '../query-context'
import { forgetQuery } from '../recent-queries'
import { queryResources } from '../query-lineage'
import { phase, text } from '../resources'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const route = useRoute(),
  router = useRouter()
const query = ref<Resource>(),
  loading = ref(false),
  error = ref('')
const resources = ref<Partial<Record<Kind, Resource[]>>>({})
const errors = ref<Partial<Record<Kind, string>>>({})
const tabs = ['Definition', 'Runs', 'Models', 'Predictions'] as const
const activeTab = computed(() =>
  tabs.find((tab) => {
    const path = location(tab.toLowerCase()).path
    return route.path === path || route.path.startsWith(`${path}/`)
  }),
)
const statement = computed(() => text(query.value?.spec?.pql).trim())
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
provide(queryContextKey, {
  query,
  rows,
  errors,
  loading,
  refresh,
  location,
  update: (r) => {
    query.value = r
  },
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
  <nav class="query-breadcrumb" aria-label="Breadcrumb">
    <RouterLink to="/queries" aria-label="Back to all queries">Queries</RouterLink>
    <template v-if="query && activeTab">
      <span aria-hidden="true">/</span>
      <span>{{ query.name }}</span>
      <span aria-hidden="true">/</span>
      <RouterLink
        v-if="activeTab === 'Runs' && route.path !== location('runs').path"
        :to="location('runs')"
        aria-label="Back to training runs"
        >Runs</RouterLink
      >
      <span v-else aria-current="page">{{ activeTab }}</span>
    </template>
  </nav>
  <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
  <template v-else-if="query">
    <div class="query-workspace-heading">
      <div class="query-workspace-title">
        <div class="query-name">
          <h1>{{ query.name }}</h1>
          <StatusGlyph
            :value="queryPhase"
            :severity="queryPhase === 'Ready' ? 'success' : 'secondary'"
          />
        </div>
        <p v-if="statement" class="query-statement" :title="statement">{{ statement }}</p>
      </div>
      <Button
        v-if="activeTab === 'Runs' && route.query.create !== '1'"
        label="New training"
        severity="secondary"
        outlined
        size="small"
        @click="router.push(location('runs', { create: '1' }))"
      >
        <template #icon><UiIcon name="plus" /></template>
      </Button>
    </div>
    <nav class="query-tabs query-workspace-tabs" aria-label="Query navigation">
      <RouterLink
        v-for="tab in tabs"
        :key="tab"
        :to="location(tab.toLowerCase())"
        :class="{ 'router-link-active': activeTab === tab }"
        :aria-current="activeTab === tab ? 'page' : undefined"
        >{{ tab }}</RouterLink
      >
    </nav>
    <RouterView :key="query.uid" />
  </template>
  <p v-else role="status">Opening query…</p>
</template>

<style scoped>
.query-breadcrumb {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 0.35rem;
  margin-bottom: 0.7rem;
  color: var(--color-muted);
  font-size: 0.75rem;
  overflow-wrap: anywhere;
}
.query-breadcrumb a {
  color: inherit;
}
.query-breadcrumb a:hover {
  color: var(--color-primary);
  text-decoration: underline;
}
.query-workspace-heading {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 0.75rem 1.5rem;
  margin: 0 0 1rem;
}
.query-workspace-title {
  min-width: 0;
}
.query-name {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.35rem 1.15rem;
}
.query-name h1 {
  margin: 0;
  font-size: 1.8rem;
  overflow-wrap: anywhere;
}
.query-statement {
  margin: 0.4rem 0 0;
  color: var(--color-muted);
  font-size: 0.8rem;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.query-workspace-heading :deep(.p-button) {
  flex-shrink: 0;
  margin-top: 0.2rem;
}
.query-workspace-tabs {
  gap: clamp(0.85rem, 3vw, 1.75rem);
  margin-bottom: 0.85rem;
  border-color: var(--color-border);
}
.query-workspace-tabs a {
  padding-inline: 0;
  color: var(--color-muted);
  font-size: 0.8rem;
  font-weight: 500;
}
.query-workspace-tabs .router-link-active {
  color: var(--color-primary);
  border-color: currentColor;
  font-weight: 650;
}
@media (max-width: 460px) {
  .query-workspace-heading {
    flex-wrap: wrap;
  }
  .query-workspace-heading :deep(.p-button) {
    margin-top: 0;
  }
}
</style>

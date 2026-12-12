<script setup lang="ts">
import { fieldHelp } from './field-help'
import FieldHelp from './components/FieldHelp.vue'
import UiIcon from './components/UiIcon.vue'
import Select from 'primevue/select'

import { computed, nextTick, onMounted, onUnmounted, ref, watch, watchEffect } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Button from 'primevue/button'
import RefreshButton from './components/RefreshButton.vue'
import InputText from 'primevue/inputtext'
import Message from 'primevue/message'
import {
  connectBrowser,
  disconnectBrowser,
  discoverBrowserProviders,
  refreshAccessContexts,
  restoreBrowserSession,
  selectAccessContext,
  session,
} from './api'
import { refreshRecentQueries } from './recent-queries'
import { queryDefinitionLocation } from './query-resource-navigation'
import { hasContextDraft } from './context-drafts'
const router = useRouter()
const route = useRoute()
const namespace = ref(''),
  token = ref(''),
  error = ref('')
const navigation = [
  { path: '/data', label: 'Data', icon: 'data' },
  { path: '/queries', label: 'Queries', icon: 'query' },
  { path: '/activity', label: 'Activity', icon: 'activity' },
  { path: '/settings', label: 'Settings', icon: 'settings' },
] as const
const inQueries = computed(() => /^\/(queries|train|model|predict)(?:\/|$)/.test(route.path))
const activeQueryUid = computed(() => (route.params.queryName ? route.query.queryUid : undefined))
const queriesExpanded = ref(inQueries.value)
watch([inQueries, () => route.params.queryName], () => {
  queriesExpanded.value = inQueries.value
})
watch(
  () => session.epoch,
  () => {
    // The Queries index supplies its first page directly.
    if (session.token && route.path !== '/queries') void refreshRecentQueries()
  },
)
const dataNavigation = [
  { path: '/data/connections', label: 'Connections' },
  { path: '/data/tables', label: 'Tables' },
  { path: '/data/graphs', label: 'Graphs' },
]
const dataNavigationPath = computed(() => {
  if (route.path.startsWith('/data/table-snapshots')) return '/data/tables'
  if (route.path.startsWith('/data/graph-snapshots')) return '/data/graphs'
  return route.path === '/data' ? '/data/tables' : route.path
})
const assetBase = import.meta.env.BASE_URL
const restoring = ref(true)
const signingIn = ref(false)
const showTokenForm = ref(false)
function toggleTokenForm() {
  showTokenForm.value = !showTokenForm.value
  token.value = ''
  error.value = ''
}
const discoveryFailed = ref(false)
const switching = ref(false)
const proposedContext = ref('')
const activeContext = computed(() =>
  session.contexts.find((context) => context.id === session.contextId),
)
const workspaceLabels = computed(() => {
  const titles = new Map<string, string>()
  for (const context of session.contexts) {
    titles.set(context.namespace, context.workspace_title?.trim() || context.namespace)
  }
  const counts = new Map<string, number>()
  for (const title of titles.values()) counts.set(title, (counts.get(title) || 0) + 1)
  const labels = new Map<string, string>()
  for (const [namespace, title] of titles) {
    labels.set(namespace, counts.get(title)! > 1 ? `${title} (${namespace})` : title)
  }
  return labels
})
const workspaceName = computed(() => {
  if (activeContext.value) return workspaceLabels.value.get(activeContext.value.namespace)
  return session.token ? session.workspaceTitle || session.namespace : ''
})
watchEffect(() => {
  document.title = workspaceName.value ? `${workspaceName.value} · Prokrust` : 'Prokrust'
})
const activeContextDescription = computed(() =>
  activeContext.value
    ? `${activeContext.value.namespace} / ${activeContext.value.service_account}`
    : undefined,
)
const groupedContexts = computed(() =>
  [...workspaceLabels.value]
    .sort((a, b) => a[1].localeCompare(b[1]))
    .map(([namespace, label]) => ({
      label,
      entries: session.contexts
        .filter((context) => context.namespace === namespace)
        .sort((a, b) => a.service_account.localeCompare(b.service_account))
        .map((context) => ({
          ...context,
          label: `${label} / ${context.service_account}${context.display_name ? ` · ${context.display_name}` : ''}`,
        })),
    })),
)
const returnPathKey = 'prokrust.sign-in-destination'
function rememberSignInDestination() {
  try {
    sessionStorage.setItem(returnPathKey, JSON.stringify({ path: route.fullPath, at: Date.now() }))
  } catch {
    // Sign-in remains available when browser storage is disabled.
  }
}
function signInWithProvider(loginUrl: string) {
  rememberSignInDestination()
  window.location.assign(loginUrl)
}
async function restoreSignInDestination() {
  try {
    const raw = sessionStorage.getItem(returnPathKey)
    sessionStorage.removeItem(returnPathKey)
    if (!raw) return
    const saved = JSON.parse(raw)
    if (
      typeof saved.path !== 'string' ||
      !saved.path.startsWith('/') ||
      saved.path.startsWith('//') ||
      saved.path.includes('\\') ||
      typeof saved.at !== 'number' ||
      Date.now() - saved.at > 30 * 60 * 1000
    )
      return
    await router.isReady()
    // The authentication callback lands at the application root, which the
    // router may already have normalized to Data. Keep other explicit links.
    if (['/ui', '/ui/', '/ui/data'].includes(window.location.pathname))
      await router.replace(saved.path)
  } catch {
    // Stale or unavailable storage must not prevent opening the workspace.
  }
}
async function initialize() {
  error.value = ''
  discoveryFailed.value = false
  restoring.value = true
  try {
    await router.isReady()
    await discoverBrowserProviders()
    await restoreBrowserSession()
    if (session.identity) await restoreSignInDestination()
  } catch (cause) {
    discoveryFailed.value = true
    error.value = (cause as Error).message
  } finally {
    restoring.value = false
  }
}
function revalidateAccess() {
  if (session.identity) void refreshAccessContexts().catch(() => {})
}
onMounted(() => {
  void initialize()
  window.addEventListener('focus', revalidateAccess)
})
onUnmounted(() => {
  window.removeEventListener('focus', revalidateAccess)
})
async function changeContext(id: string) {
  if (!id || id === session.contextId || switching.value) return
  if (
    hasContextDraft() &&
    !window.confirm('Switch workspace context? Unsaved changes in this view may be lost.')
  ) {
    // PrimeVue commits the highlighted option before emitting the selection.
    // Republish the active context when the user keeps the current draft.
    proposedContext.value = id
    await nextTick()
    proposedContext.value = ''
    return
  }
  const hadContext = !!session.contextId
  switching.value = true
  error.value = ''
  try {
    // Unmount the old view before changing the route. Its namespace-specific
    // deep link must never be evaluated by the new credentials.
    if (selectAccessContext(id)) {
      await nextTick()
      if (!hadContext) return
      const { path } = router.currentRoute.value
      const collection = path.match(
        /^\/data\/(connections|tables|graphs|table-snapshots|graph-snapshots)(?:\/|$)/,
      )?.[1]
      const destination = path.startsWith('/queries')
        ? '/queries'
        : collection
          ? `/data/${collection}`
          : /^\/(train|model|predict)(?:\/|$)/.test(path)
            ? '/' + path.split('/')[1]
            : path
      await router.replace({ path: destination, query: {}, hash: '' })
    }
  } finally {
    switching.value = false
  }
}
async function reloadAccess() {
  error.value = ''
  try {
    await refreshAccessContexts()
  } catch (cause) {
    error.value = (cause as Error).message
  }
}
async function signIn() {
  if (signingIn.value) return
  signingIn.value = true
  try {
    await connectBrowser(namespace.value.trim(), token.value)
    showTokenForm.value = false
    token.value = ''
    error.value = ''
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    signingIn.value = false
  }
}
function focusMain() {
  document.getElementById('main')?.focus()
}
async function signOut() {
  error.value = ''
  try {
    await disconnectBrowser()
  } catch (e) {
    error.value = (e as Error).message
  }
  token.value = ''
}
</script>
<template>
  <a class="skip" href="#main" @click.prevent="focusMain">Skip to content</a>
  <header class="app-header">
    <div class="header-workspace">
      <RouterLink to="/data" class="brand" aria-label="Prokrust home">
        <img :src="`${assetBase}brand/prokrust-symbol-color.png`" alt="" />
      </RouterLink>
      <strong v-if="workspaceName" class="workspace-title" :title="session.namespace">{{
        workspaceName
      }}</strong>
    </div>
    <div class="session">
      <template v-if="session.identity">
        <details class="session-identity">
          <summary :title="session.identity.email || 'Email unavailable'">
            {{ session.identity.email || 'Email unavailable' }}
          </summary>
          <div class="panel identity-panel">
            <strong>Groups ({{ session.identity.groups.length }})</strong>
            <ul v-if="session.identity.groups.length" aria-label="Groups" tabindex="0">
              <li v-for="group in session.identity.groups" :key="group">{{ group }}</li>
            </ul>
            <p v-else class="muted">No groups supplied by the sign-in provider.</p>
          </div>
        </details>
      </template>
      <template v-else-if="session.token">
        <small v-if="!session.cookieSession" class="muted">Sign-in resets on reload</small>
        <span class="namespace" :title="session.namespace">{{ session.namespace }}</span><span
          class="muted"
          >Kubernetes session</span
        >
      </template>
      <Button
        v-if="session.identity || session.token"
        :label="session.identity ? 'Sign out' : 'Disconnect'"
        severity="secondary"
        text
        size="small"
        @click="signOut"
      />
    </div>
  </header>
  <Message v-if="(session.token || session.identity) && error" severity="error" role="alert">{{
    error
  }}</Message>
  <main v-if="restoring" id="main" tabindex="-1" class="connect-page" aria-busy="true">
    Restoring workspace…
  </main>
  <main v-else-if="switching" id="main" tabindex="-1" class="workspace" aria-busy="true">
    Opening workspace…
  </main>

  <main
    v-else-if="!session.token && !session.identity"
    id="main"
    tabindex="-1"
    class="connect-page"
  >
    <div class="intro">
      <span class="eyebrow">YOUR PREDICTION WORKSPACE</span>
      <h1>Build on your data.<br />See what comes next.</h1>
      <p>
        Connect a namespace to explore data, define a prediction, and follow it from training to
        results.
      </p>
      <div class="intro-flow">
        <span>Data</span><span>→</span><span>Query</span><span>→</span><span>Prediction</span>
      </div>
    </div>
    <section class="panel connect-form" aria-label="Sign in">
      <span class="eyebrow">SIGN IN</span>
      <h2>Open your workspace</h2>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
      <Message v-else-if="session.accessNotice" severity="info" role="status">{{
        session.accessNotice
      }}</Message>
      <Button v-if="discoveryFailed" label="Retry sign-in discovery" @click="initialize" />
      <template v-else>
        <Button
          v-for="provider in session.providers"
          :key="provider.id"
          type="button"
          :label="
            session.providers?.length === 1 ? 'Sign in with SSO' : `Sign in with ${provider.id}`
          "
          @click="signInWithProvider(provider.login_url)"
        />
        <Button
          v-if="session.providers?.length"
          label="Use a service account token"
          severity="secondary"
          text
          :aria-expanded="showTokenForm"
          aria-controls="token-sign-in"
          :disabled="signingIn"
          @click="toggleTokenForm"
        />
        <form
          v-if="showTokenForm || !session.providers?.length"
          id="token-sign-in"
          class="token-sign-in"
          @submit.prevent="signIn"
        >
          <label for="namespace"
            ><span
              >Namespace<FieldHelp
                :label="'Namespace'"
                :text="fieldHelp('Namespace')" /></span></label
          ><InputText
            :aria-label="'Namespace'"
            id="namespace"
            v-model="namespace"
            placeholder="team-name"
            required
            autocomplete="off"
          /><label for="token"
            ><span
              >Kubernetes bearer token<FieldHelp
                :label="'Kubernetes bearer token'"
                :text="fieldHelp('Kubernetes bearer token')" /></span></label
          ><InputText
            :aria-label="'Kubernetes bearer token'"
            id="token"
            v-model="token"
            type="password"
            placeholder="Paste token"
            required
            autocomplete="off"
            spellcheck="false"
          />
          <small v-if="session.providers" class="muted"
            >The token stays in this tab until you disconnect or reload.</small
          >
          <Button
            type="submit"
            label="Open workspace →"
            :loading="signingIn"
            :disabled="signingIn"
          />
        </form>
      </template>
    </section>
  </main>
  <div v-else class="app-layout">
    <aside class="app-sidebar">
      <div class="sidebar-content">
        <span v-if="session.contexts.length || session.token" class="nav-eyebrow">Workspace</span>
        <div v-if="session.identity && session.contexts.length" class="context-picker">
          <Select
            input-id="workspace-context"
            aria-label="Namespace / ServiceAccount"
            :model-value="proposedContext || session.contextId"
            :options="groupedContexts"
            option-group-label="label"
            option-group-children="entries"
            option-value="id"
            option-label="label"
            placeholder="Choose workspace context"
            panel-class="workspace-context-options"
            :disabled="switching || !session.contexts.length"
            @update:model-value="changeContext"
            @focus="revalidateAccess"
            :pt="{
              label: {
                title: activeContextDescription,
                'aria-description': activeContextDescription,
              },
            }"
          >
            <template #value="{ placeholder }">
              <template v-if="activeContext">
                <span class="context-value-namespace" :title="workspaceName">{{
                  workspaceName
                }}</span>
                <small class="context-value-name">{{
                  activeContext.display_name || activeContext.service_account
                }}</small>
              </template>
              <template v-else>{{ placeholder }}</template>
            </template>
            <template #option="{ option }">
              <span class="context-option">{{
                option.display_name
                  ? `${option.display_name} · ${option.service_account}`
                  : option.service_account
              }}</span>
            </template>
          </Select>
        </div>
        <nav
          v-if="session.contextId || session.token"
          class="workspace-navigation"
          aria-label="Workspace navigation"
        >
          <div
            v-for="item in navigation"
            :key="item.path"
            class="navigation-group"
            :data-section="item.path"
          >
            <RouterLink
              :to="item.path"
              :class="{
                'router-link-active':
                  route.path === item.path ||
                  route.path.startsWith(item.path + '/') ||
                  (item.path === '/queries' && inQueries),
              }"
            >
              <UiIcon :name="item.icon" />{{ item.label }}
            </RouterLink>
            <nav
              v-if="item.path === '/data' && route.path.startsWith('/data')"
              class="workspace-subnavigation"
              aria-label="Data navigation"
            >
              <RouterLink
                v-for="collection in dataNavigation"
                :key="collection.path"
                :to="collection.path"
                :aria-current="
                  dataNavigationPath === collection.path ||
                  dataNavigationPath.startsWith(collection.path + '/')
                    ? 'page'
                    : undefined
                "
                :class="{
                  'router-link-active':
                    dataNavigationPath === collection.path ||
                    dataNavigationPath.startsWith(collection.path + '/'),
                }"
              >
                {{ collection.label }}
              </RouterLink>
            </nav>
            <template v-if="item.path === '/queries' && session.recentQueries.length">
              <button
                type="button"
                class="query-disclosure"
                aria-label="Recent queries"
                title="Recently updated queries"
                aria-controls="recent-queries"
                :aria-expanded="queriesExpanded"
                @click="queriesExpanded = !queriesExpanded"
              >
                <UiIcon name="chevron" :size="15" />
              </button>
              <nav
                v-show="queriesExpanded"
                id="recent-queries"
                class="workspace-subnavigation"
                aria-label="Recent queries"
              >
                <RouterLink
                  v-for="query in session.recentQueries"
                  :key="query.uid"
                  :to="queryDefinitionLocation(query)"
                  active-class=""
                  :title="query.name"
                  :aria-current="activeQueryUid === query.uid ? 'page' : undefined"
                  :class="{ 'router-link-active': activeQueryUid === query.uid }"
                  >{{ query.name }}</RouterLink
                >
              </nav>
            </template>
          </div>
        </nav>
        <template v-else>
          <span id="system-menu-title" class="nav-eyebrow system-eyebrow">System</span>
          <nav
            class="workspace-navigation"
            data-section="/settings"
            aria-labelledby="system-menu-title"
          >
            <RouterLink
              to="/settings/installation/license"
              :class="{ 'router-link-active': route.path.startsWith('/settings/installation/') }"
            >
              <UiIcon name="settings" />Installation
            </RouterLink>
            <RouterLink to="/settings/browser"><UiIcon name="browser" />Browser</RouterLink>
          </nav>
        </template>
        <a class="sidebar-docs" href="https://docs.prokrust.ai"
          ><UiIcon name="book" />Documentation</a
        >
      </div>
    </aside>
    <main
      v-if="session.identity && !session.contextId && !route.meta.settings"
      id="main"
      tabindex="-1"
      class="workspace"
    >
      <h1>
        {{ session.contexts.length ? 'Choose a workspace context' : 'No workspaces available' }}
      </h1>
      <Message v-if="session.accessNotice" severity="warn" role="status">{{
        session.accessNotice
      }}</Message>
      <p v-if="session.contexts.length">
        Select a namespace and ServiceAccount in the workspace menu to continue.
      </p>
      <RefreshButton label="Refresh access" outlined @click="reloadAccess" />
    </main>
    <main
      v-else
      id="main"
      tabindex="-1"
      class="workspace"
      :class="{ 'data-workspace': dataNavigationPath.startsWith('/data/') }"
    >
      <RouterView :key="session.epoch" />
    </main>
  </div>
  <footer class="app-footer">
    <a class="footer-brand" href="https://prokrust.ai" aria-label="Prokrust website">
      <img
        class="footer-brand-light"
        :src="`${assetBase}brand/prokrust-horizontal-black.svg`"
        alt=""
      />
      <img
        class="footer-brand-dark"
        :src="`${assetBase}brand/prokrust-horizontal-white.svg`"
        alt=""
      />
    </a>
    <span>Any data will fit.</span>
  </footer>
</template>

<style scoped>
.token-sign-in {
  display: grid;
  gap: 12px;
  min-width: 0;
}
</style>

import { createRouter, createWebHistory, type RouterHistory } from 'vue-router'

const uiBase = '/ui/'

export function legacyUiLocation(
  location: Pick<Location, 'origin' | 'pathname' | 'search' | 'hash'>,
) {
  if (location.pathname !== uiBase && location.pathname !== '/ui') return
  const legacyPath = location.hash.slice(1)
  if (!legacyPath.startsWith('/') || legacyPath.startsWith('//')) return
  const target = new URL(`/ui${legacyPath}`, location.origin)
  if (!target.pathname.startsWith(uiBase)) return
  const search =
    location.search && target.search
      ? `${location.search}&${target.search.slice(1)}`
      : location.search || target.search
  return `${target.pathname}${search}${target.hash}`
}

const data = () => import('./views/DataView.vue')
const train = () => import('./views/TrainView.vue')
const model = () => import('./views/ModelView.vue')
const predict = () => import('./views/PredictView.vue')

export function createUiRouter(history: RouterHistory) {
  return createRouter({
    history,
    scrollBehavior(to, from, savedPosition) {
      if (savedPosition) return savedPosition
      if (to.path === from.path && to.hash === from.hash) return false
      if (to.hash) return { el: to.hash, top: 16 }
      return { top: 0 }
    },
    routes: [
      { path: '/', redirect: '/data' },
      { path: '/activity', component: () => import('./views/ActivityView.vue') },
      { path: '/data', component: data },
      {
        path: '/data/:collection(connections|tables|graphs|table-snapshots|graph-snapshots)/:resourceName?',
        component: data,
      },
      { path: '/queries', component: () => import('./views/QueriesView.vue') },
      { path: '/queries/new', component: () => import('./views/QueryView.vue') },
      {
        path: '/queries/:queryName',
        component: () => import('./views/QueryWorkspaceView.vue'),
        children: [
          {
            path: '',
            redirect: (to) => ({
              path: `${to.path.replace(/\/$/, '')}/definition`,
              query: to.query,
              hash: to.hash,
            }),
          },
          { path: 'definition', component: () => import('./views/QueryView.vue') },
          { path: 'runs', component: train },
          { path: 'runs/:runType(run|study)/:resourceName', component: train },
          { path: 'models/:resourceName?', component: model },
          { path: 'predictions', component: predict },
          {
            path: 'predictions/:predictionType(run|endpoint)/:resourceName',
            component: predict,
          },
        ],
      },
      { path: '/query', redirect: '/queries/new' },
      { path: '/train', component: train },
      { path: '/train/:runType(run|study)/:resourceName', component: train },
      { path: '/model/:resourceName?', component: model },
      {
        path: '/settings',
        component: () => import('./views/SettingsView.vue'),
        meta: { settings: true },
        children: [
          { path: '', redirect: '/settings/workspace/storage' },
          { path: 'browser', component: () => import('./views/BrowserSettingsView.vue') },
          {
            path: 'workspace/:settingsTab(storage|policy|ballista)?',
            component: () => import('./views/SetupView.vue'),
          },
          {
            path: 'installation/:settingsTab(license|connectors)?',
            component: () => import('./views/InstallationSettingsView.vue'),
          },
        ],
      },
      {
        path: '/license',
        redirect: (to) => ({
          path: '/settings/installation',
          query: { ...to.query, tab: 'license' },
          hash: to.hash,
        }),
      },
      {
        path: '/setup',
        redirect: (to) => ({ path: '/settings/workspace', query: to.query, hash: to.hash }),
      },
      { path: '/predict', component: predict },
      { path: '/predict/:predictionType(run|endpoint)/:resourceName', component: predict },
      { path: '/:pathMatch(.*)*', redirect: '/data' },
    ],
  })
}

export function createBrowserUiRouter() {
  const legacy = legacyUiLocation(window.location)
  if (legacy) window.history.replaceState(window.history.state, '', legacy)
  return createUiRouter(createWebHistory(uiBase))
}

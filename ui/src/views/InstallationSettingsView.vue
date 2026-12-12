<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { session } from '../api'
import UiIcon from '../components/UiIcon.vue'
import LicenseView from './LicenseView.vue'
import InstalledConnectors from '../components/InstalledConnectors.vue'

const route = useRoute()
const router = useRouter()
const tabs = [
  { id: 'license', label: 'License', icon: 'key' },
  { id: 'connectors', label: 'Installed connectors', icon: 'link' },
] as const
const activeTab = computed(
  () =>
    tabs.find(({ id }) => id === route.params.settingsTab)?.id ??
    tabs.find(({ id }) => id === route.query.tab)?.id ??
    'license',
)
function selectTab(tab: (typeof tabs)[number]['id']) {
  if (tab === activeTab.value) return
  const { tab: _legacyTab, ...query } = route.query
  void router.push({ path: `/settings/installation/${tab}`, query })
}
function handleTabKey(event: KeyboardEvent) {
  if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return
  const buttons = Array.from(
    (event.currentTarget as HTMLElement).querySelectorAll<HTMLButtonElement>('[role="tab"]'),
  )
  const current = buttons.indexOf(event.target as HTMLButtonElement)
  const next =
    event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? buttons.length - 1
        : (current + (event.key === 'ArrowRight' ? 1 : -1) + buttons.length) % buttons.length
  event.preventDefault()
  buttons[next]?.focus()
  buttons[next]?.click()
}
</script>

<template>
  <div class="settings-page">
    <header class="settings-heading">
      <h1>Installation</h1>
    </header>
    <div
      class="settings-tabs"
      role="tablist"
      aria-label="Installation settings"
      @keydown="handleTabKey"
    >
      <button
        v-for="tab in tabs"
        :key="tab.id"
        :id="`tab-${tab.id}`"
        role="tab"
        :tabindex="activeTab === tab.id ? 0 : -1"
        type="button"
        :aria-selected="activeTab === tab.id"
        :aria-controls="`installation-${tab.id}`"
        @click="selectTab(tab.id)"
      >
        <UiIcon :name="tab.icon" />
        {{ tab.label }}
      </button>
    </div>
    <div
      v-show="activeTab === 'license'"
      id="installation-license"
      role="tabpanel"
      aria-labelledby="tab-license"
      aria-label="License"
    >
      <LicenseView embedded />
    </div>
    <div
      v-show="activeTab === 'connectors'"
      id="installation-connectors"
      role="tabpanel"
      aria-labelledby="tab-connectors"
      aria-label="Installed connectors"
    >
      <InstalledConnectors v-if="session.token" />
      <p v-else class="settings-empty">
        The connector catalog requires an authorized workspace context.
      </p>
    </div>
  </div>
</template>

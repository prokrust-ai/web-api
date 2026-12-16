<script setup lang="ts">
import SectionNavigation from '../components/SectionNavigation.vue'
import { computed } from 'vue'
import { useRoute } from 'vue-router'
import { session } from '../api'
import UiIcon from '../components/UiIcon.vue'

const route = useRoute()
const scope = computed(() => route.path.split('/')[2])
</script>

<template>
  <div class="settings-shell">
    <SectionNavigation title="Settings">
      <nav class="settings-scopes" aria-label="Settings scope">
        <RouterLink
          to="/settings/workspace/storage"
          :aria-current="scope === 'workspace' ? 'true' : undefined"
        >
          <UiIcon name="cube" />
          Workspace
        </RouterLink>
        <RouterLink
          to="/settings/installation/license"
          :aria-current="scope === 'installation' ? 'true' : undefined"
        >
          <UiIcon name="settings" />
          Installation
        </RouterLink>
        <RouterLink to="/settings/browser" :aria-current="scope === 'browser' ? 'true' : undefined">
          <UiIcon name="browser" />
          Browser
        </RouterLink>
      </nav>
    </SectionNavigation>
    <section v-if="scope === 'workspace' && !session.token" class="settings-page">
      <header class="settings-heading"><h1>Workspace</h1></header>
      <p class="settings-empty">
        {{
          session.contexts.length
            ? 'Select a workspace to view its settings.'
            : 'You have no available workspaces.'
        }}
      </p>
    </section>
    <RouterView v-else />
  </div>
</template>

<style>
.settings-shell,
.settings-page {
  display: grid;
  gap: 16px;
  min-width: 0;
}
.settings-scopes {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--color-border);
}
.settings-scopes a,
.settings-tabs button {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-height: 36px;
  padding: 7px 11px;
  color: var(--color-muted);
  font-weight: 600;
  line-height: 1.35;
}
.settings-scopes a {
  border: 1px solid transparent;
  border-radius: 7px;
}
.settings-scopes a[aria-current],
.settings-scopes a:hover,
.settings-tabs button:hover {
  background: var(--color-subtle);
  color: var(--color-graphite-text);
}
.settings-scopes a[aria-current] {
  border-color: var(--color-border);
}
.settings-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  border-bottom: 1px solid var(--color-border);
}
.settings-tabs button {
  appearance: none;
  background: transparent;
  border: 0;
  border-bottom: 2px solid transparent;
  border-radius: 5px 5px 0 0;
  cursor: pointer;
}
.settings-tabs button[aria-selected='true'] {
  border-bottom-color: var(--color-primary);
  color: var(--color-primary);
}
.settings-heading,
.settings-card-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 12px;
}
.settings-heading h1,
.settings-card-header h2,
.settings-card-header h3 {
  margin: 0;
}
.settings-card-header code,
.settings-heading code {
  overflow-wrap: anywhere;
}
.settings-heading p,
.settings-card-header p {
  margin: 4px 0 0;
  color: var(--color-muted);
}
.settings-card.panel {
  padding: clamp(14px, 2vw, 22px);
  gap: 16px;
}
.settings-card > p,
.settings-aside p {
  margin: 0;
}
.settings-card-section {
  display: grid;
  gap: 12px;
  min-width: 0;
}
.settings-card-section > h3,
.settings-card-section > p {
  margin: 0;
}
.settings-split {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(220px, 0.34fr);
  align-items: start;
  gap: 16px;
}
.settings-aside {
  display: grid;
  gap: 12px;
  min-width: 0;
  overflow-wrap: anywhere;
}
.settings-aside .panel,
.settings-field-group {
  padding: 14px;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  min-width: 0;
}
.settings-field-group {
  background: var(--color-background);
}
.settings-aside h3,
.settings-field-group h3 {
  font-size: 14px;
  margin: 0 0 8px;
}
.settings-aside .resource-health {
  gap: 8px;
}
.settings-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  border-top: 1px solid var(--color-border);
  padding-top: 12px;
}
.settings-actions .actions,
.settings-card-header .actions {
  gap: 8px;
}
.settings-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 13px;
}
.settings-table th,
.settings-table td {
  text-align: left;
  padding: 10px 12px;
  overflow-wrap: anywhere;
}
.settings-table th {
  background: var(--color-subtle);
  color: var(--color-muted);
  font-size: 12px;
  white-space: nowrap;
}
.settings-table tbody tr + tr td {
  border-top: 1px solid var(--color-border);
}
.settings-table td {
  vertical-align: top;
}
.settings-table-container {
  border: 1px solid var(--color-border);
  border-radius: 8px;
  overflow: auto;
}
.settings-empty {
  padding: 14px;
  border: 1px dashed var(--color-border);
  border-radius: 8px;
  color: var(--color-muted);
  background: var(--color-background);
}
@media (max-width: 860px) {
  .settings-split {
    grid-template-columns: minmax(0, 1fr);
  }
}
@media (pointer: coarse) {
  .settings-scopes a,
  .settings-tabs button {
    min-height: 44px;
  }
}
</style>

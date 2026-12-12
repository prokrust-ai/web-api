<script setup lang="ts">
import { onScopeDispose, ref } from 'vue'
import type { ConnectorProvider } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import RefreshButton from './RefreshButton.vue'
import Message from 'primevue/message'
import StatusGlyph from './StatusGlyph.vue'
import { errorText, options, providerCatalog, session } from '../api'

const providers = ref<ConnectorProvider[]>([])
const loading = ref(false)
const loaded = ref(false)
const error = ref('')
let controller = new AbortController()
async function refresh() {
  controller.abort()
  const current = (controller = new AbortController())
  loading.value = true
  error.value = ''
  try {
    const result = await providerCatalog.listConnectorProviders(
      { namespace: session.namespace },
      options(current.signal),
    )
    if (current.signal.aborted) return
    providers.value = result.providers
    loaded.value = true
  } catch (e) {
    if (!current.signal.aborted) {
      loaded.value = false
      error.value = errorText(e)
    }
  } finally {
    if (!current.signal.aborted) loading.value = false
  }
}
void refresh()
onScopeDispose(() => controller.abort())
</script>

<template>
  <section class="panel stack settings-card" aria-label="Installed connector providers">
    <header class="settings-card-header">
      <div>
        <h2>Installed connectors</h2>
        <p>
          Read-only catalog visible to <code>{{ session.namespace }}</code>.
        </p>
      </div>
      <RefreshButton
        label="Refresh connectors"
        severity="secondary"
        :loading="loading"
        @click="refresh"
      />
    </header>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <p v-if="loading && !loaded" class="settings-empty" role="status">Loading connectors…</p>
    <p v-else-if="loaded && !providers.length" class="settings-empty">
      No connector providers are registered.
    </p>
    <div
      v-else-if="loaded"
      class="settings-table-container"
      role="region"
      aria-label="Connector provider inventory"
      tabindex="0"
    >
      <table class="settings-table connector-inventory" aria-label="Installed connector providers">
        <thead>
          <tr>
            <th scope="col">Provider</th>
            <th scope="col">Status</th>
            <th scope="col">Connection types</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="provider in providers" :key="provider.id">
            <td>
              <strong>{{ provider.displayName || provider.id }}</strong>
              <small
                v-if="provider.displayName && provider.displayName !== provider.id"
                class="muted"
              >
                {{ provider.id }}
              </small>
            </td>
            <td>
              <StatusGlyph
                :value="provider.enabled ? 'Enabled' : 'Disabled'"
                :severity="provider.enabled ? 'success' : 'secondary'"
              />
            </td>
            <td>
              {{
                provider.connections
                  .map((connection) => connection.displayName || connection.type?.kind || '')
                  .filter(Boolean)
                  .join(', ') || 'None'
              }}
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.connector-inventory {
  min-width: 405px;
}
.connector-inventory td:first-child {
  width: 36%;
}
.connector-inventory small {
  display: block;
}
</style>

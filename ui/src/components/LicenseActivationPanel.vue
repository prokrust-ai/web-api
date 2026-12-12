<script setup lang="ts">
import { onScopeDispose, ref, watch } from 'vue'
import Button from 'primevue/button'
import Message from 'primevue/message'
import UiIcon from './UiIcon.vue'
import { Code, ConnectError } from '@connectrpc/connect'
import { licensing, licenseOptions, session, errorText } from '../api'
import type { GetLicenseActivationResponse } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/licensing_pb'
const emit = defineEmits<{ confirmed: [] }>()
const activation = ref<GetLicenseActivationResponse>()
const loading = ref(false),
  checking = ref(false),
  error = ref(''),
  notice = ref(''),
  copied = ref('')
let current: AbortController | undefined
let deadline: ReturnType<typeof setTimeout> | undefined
function cancel(message = '') {
  current?.abort()
  clearTimeout(deadline)
  loading.value = false
  checking.value = false
  if (message) notice.value = message
}
function wait(milliseconds: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const aborted = () => {
      clearTimeout(timer)
      reject(new Error('Cancelled'))
    }
    const timer = setTimeout(() => {
      signal.removeEventListener('abort', aborted)
      resolve()
    }, milliseconds)
    signal.addEventListener('abort', aborted, { once: true })
    if (signal.aborted) aborted()
  })
}
async function load(poll = false) {
  cancel()
  const operation = new AbortController()
  current = operation
  loading.value = true
  checking.value = poll
  error.value = ''
  notice.value = ''
  copied.value = ''
  deadline = setTimeout(
    () => {
      if (current !== operation) return
      cancel(
        poll
          ? 'Activation is still unconfirmed after 60 seconds. DNS propagation can take longer; verify the exact TXT record and check again.'
          : 'Activation status request timed out. Try loading activation details again.',
      )
    },
    poll ? 60_000 : 15_000,
  )
  try {
    do {
      const response = await licensing.getLicenseActivation(
        {},
        { ...licenseOptions('license_activation', operation.signal), timeoutMs: 15_000 },
      )
      if (operation.signal.aborted || current !== operation) return
      activation.value = response
      if (!poll || response.ready) {
        if (poll) {
          notice.value =
            'Activation confirmed. Refreshing the license report; allowance collection may take another reconciliation.'
          emit('confirmed')
        }
        return
      }
      await wait(
        Math.max(15, Math.min(30, response.retryIntervalSeconds || 15)) * 1000,
        operation.signal,
      )
    } while (!operation.signal.aborted)
  } catch (cause) {
    if (!operation.signal.aborted && current === operation) {
      const code = ConnectError.from(cause).code
      if (
        [Code.PermissionDenied, Code.Unauthenticated, Code.NotFound].includes(code) ||
        (code === Code.Unavailable && session.installationPermissions.license_activation === true)
      ) {
        activation.value = undefined
        copied.value = ''
      }
      error.value =
        code === Code.Unavailable
          ? 'The activation service is unavailable. Try loading activation details later.'
          : code === Code.PermissionDenied
            ? 'Installation administrator access is required to read activation details.'
            : code === Code.NotFound
              ? 'LicenseActivation/default is not installed. Ask the installation administrator to configure activation, then reload these details.'
              : errorText(cause)
    }
  } finally {
    if (current === operation) {
      clearTimeout(deadline)
      loading.value = false
      checking.value = false
    }
  }
}
async function copy(value: string, label: string) {
  try {
    await navigator.clipboard.writeText(value)
    copied.value = label + ' copied.'
  } catch {
    error.value = 'Clipboard access unavailable. Select and copy the displayed TXT record manually.'
  }
}
watch(
  () => session.epoch,
  () => {
    cancel()
    activation.value = undefined
    error.value = ''
    notice.value = ''
  },
)
onScopeDispose(() => cancel())
</script>
<template>
  <section class="panel stack settings-card" aria-label="Installation activation administration">
    <header class="settings-card-header">
      <div>
        <h2>Installation activation (admin)</h2>
        <p>Verify the DNS record for this installation.</p>
      </div>
      <Button
        label="Load activation details (admin)"
        severity="secondary"
        outlined
        :disabled="loading"
        @click="load()"
      />
    </header>
    <p v-if="loading" role="status">
      {{ checking ? 'Checking activation for up to 60 seconds…' : 'Loading activation details…' }}
    </p>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <Message v-if="notice" severity="info" role="status">{{ notice }}</Message>
    <p v-if="copied" class="muted" role="status">{{ copied }}</p>
    <template v-if="activation">
      <p class="activation-status" :class="{ ready: activation.ready }">
        <UiIcon :name="activation.ready ? 'check' : 'clock'" />
        <strong
          >Last read status: {{ activation.ready ? 'Active' : 'Awaiting DNS verification' }}</strong
        >
      </p>
      <p v-if="activation.message">{{ activation.message }}</p>
      <template v-if="activation.dnsName && activation.dnsValue">
        <div class="settings-field-group settings-card-section">
          <h3>TXT record</h3>
          <dl class="activation-record">
            <dt>DNS record name</dt>
            <dd>
              <code class="activation-value">{{ activation.dnsName }}</code>
              <Button
                label="Copy TXT name"
                severity="secondary"
                size="small"
                outlined
                @click="copy(activation.dnsName, 'TXT name')"
              />
            </dd>
            <dt>DNS record value</dt>
            <dd>
              <code class="activation-value">{{ activation.dnsValue }}</code>
              <Button
                label="Copy TXT value"
                severity="secondary"
                size="small"
                outlined
                @click="copy(activation.dnsValue, 'TXT value')"
              />
            </dd>
          </dl>
        </div>
        <p class="muted">
          Publish the exact TXT name and value. The controller retries about every
          {{ activation.retryIntervalSeconds || 15 }} seconds plus reconciliation time. DNS
          propagation may take longer than the 60-second status check.
        </p>
      </template>
      <p v-else-if="!activation.ready" class="muted">
        No DNS challenge is available yet. Reload after the controller has reconciled the activation
        resource.
      </p>
    </template>
    <div v-if="loading || (activation && !activation.ready)" class="actions activation-actions">
      <Button
        v-if="activation && !activation.ready"
        label="I created the record — check status"
        :disabled="loading"
        @click="load(true)"
      />
      <Button
        v-if="loading"
        label="Cancel status check"
        severity="secondary"
        outlined
        @click="cancel('Status check cancelled. You can check again.')"
      />
    </div>
  </section>
</template>

<style scoped>
.activation-status {
  display: flex;
  align-items: center;
  gap: 7px;
  color: var(--color-warning);
}
.activation-status.ready {
  color: var(--color-success);
}
.activation-record {
  display: grid;
  gap: 6px;
  margin: 0;
}
.activation-record dt {
  color: var(--color-muted);
  font-size: 12px;
  font-weight: 600;
}
.activation-record dt:not(:first-child) {
  margin-top: 6px;
}
.activation-record dd {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  gap: 8px;
  min-width: 0;
  margin: 0;
}
.activation-value {
  flex: 1 1 215px;
  padding: 7px 9px;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  background: var(--color-surface);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  user-select: all;
}
.activation-actions {
  justify-content: flex-end;
  padding-top: 12px;
  border-top: 1px solid var(--color-border);
}
</style>

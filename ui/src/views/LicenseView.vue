<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue'
import { Code, ConnectError } from '@connectrpc/connect'
import Button from 'primevue/button'
import StatusGlyph from '../components/StatusGlyph.vue'
import RefreshButton from '../components/RefreshButton.vue'
import Message from 'primevue/message'
import LicenseActivationPanel from '../components/LicenseActivationPanel.vue'
import { licensing, options, licenseOptions, session, errorText } from '../api'
import { capacityText, cpuCores, stateText, timestampText } from '../licensing'
import {
  LicenseReportScope,
  LicenseReportState,
  type LicenseStatus,
  type LicenseWorkloadUsage,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/licensing_pb'

defineProps<{ embedded?: boolean }>()

const canReadReport = computed(
  () => !!session.token || session.installationPermissions.license_report === true,
)
const canReadActivation = computed(
  () => !!session.token || session.installationPermissions.license_activation === true,
)
const scope = ref(session.token ? LicenseReportScope.NAMESPACE : LicenseReportScope.INSTALLATION)
function reportOptions(signal: AbortSignal) {
  return scope.value === LicenseReportScope.INSTALLATION
    ? licenseOptions('license_report', signal)
    : options(signal)
}
const status = ref<LicenseStatus>()
const workloads = ref<LicenseWorkloadUsage[]>([])
const loading = ref(false),
  error = ref(''),
  clock = ref(BigInt(Math.floor(Date.now() / 1000)))
let controller = new AbortController()
const namespace = computed(() =>
  scope.value === LicenseReportScope.NAMESPACE ? session.namespace : '',
)
const stale = computed(
  () =>
    !status.value ||
    status.value.stale ||
    !status.value.collectionSuccess ||
    !!error.value ||
    clock.value - status.value.generatedAtUnixSeconds > 90n ||
    status.value.generatedAtUnixSeconds - clock.value > 30n,
)
const expired = computed(
  () => !!status.value?.allowance && clock.value >= status.value.allowance.expiresAtUnixSeconds,
)
const observedState = computed(() =>
  status.value?.state === LicenseReportState.PENDING && status.value.allowance
    ? 'Allowance not yet valid'
    : stateText(status.value?.state ?? LicenseReportState.UNSPECIFIED),
)
const reportState = computed(() =>
  stale.value
    ? `Unknown (last known: ${observedState.value})`
    : expired.value
      ? 'Expired'
      : observedState.value,
)
const reportSeverity = computed(() =>
  stale.value || expired.value || status.value?.state === LicenseReportState.EXPIRED
    ? 'warn'
    : status.value?.state === LicenseReportState.ACTIVE
      ? 'success'
      : 'secondary',
)
const available = computed(() => {
  if (
    scope.value !== LicenseReportScope.INSTALLATION ||
    stale.value ||
    !status.value?.admissionAllowed ||
    !status.value?.allowance?.capacity ||
    !status.value.usage?.reserved ||
    expired.value
  )
    return ''
  const allowance = status.value.allowance.capacity,
    used = status.value.usage.reserved
  return `${cpuCores(allowance.cpuMillis > used.cpuMillis ? allowance.cpuMillis - used.cpuMillis : 0n)} CPU · ${Math.max(0, allowance.gpus - used.gpus)} GPU`
})
async function refresh() {
  controller.abort()
  if (!canReadReport.value) return
  const current = (controller = new AbortController())
  loading.value = true
  try {
    // Binding the first page and every continuation prevents mixing collection frames.
    for (let attempt = 0; attempt < 3; attempt++) {
      try {
        const response = await licensing.getLicenseStatus(
          { scope: scope.value, namespace: namespace.value },
          reportOptions(current.signal),
        )
        if (!response.status) throw new Error('License status is not available yet.')
        const frame = response.status
        const rows: LicenseWorkloadUsage[] = []
        let pageToken = ''
        do {
          const page = await licensing.listLicenseWorkloads(
            {
              scope: scope.value,
              namespace: namespace.value,
              pageSize: 500,
              pageToken,
              expectedSnapshotId: frame.snapshotId,
            },
            reportOptions(current.signal),
          )
          if (
            page.snapshotId !== frame.snapshotId ||
            page.collectionSuccess !== frame.collectionSuccess ||
            page.stale !== frame.stale ||
            page.scope !== frame.scope ||
            page.namespace !== frame.namespace
          )
            throw new ConnectError('License report changed; refresh again.', Code.Aborted)
          rows.push(...page.workloads)
          if (rows.length > 1024) throw new Error('License workload report exceeds the read limit.')
          pageToken = page.nextPageToken
        } while (pageToken)
        if (current.signal.aborted) return
        status.value = frame
        workloads.value = rows
        error.value = ''
        clock.value = BigInt(Math.floor(Date.now() / 1000))
        return
      } catch (e) {
        if (current.signal.aborted) return
        if (ConnectError.from(e).code !== Code.Aborted || attempt === 2) throw e
      }
    }
  } catch (e) {
    if (!current.signal.aborted) {
      const failure = ConnectError.from(e)
      if (
        [Code.PermissionDenied, Code.Unauthenticated, Code.NotFound].includes(failure.code) ||
        (failure.code === Code.Unavailable &&
          scope.value === LicenseReportScope.INSTALLATION &&
          session.installationPermissions.license_report === true)
      ) {
        status.value = undefined
        workloads.value = []
      }
      error.value =
        failure.code === Code.PermissionDenied &&
        session.installationPermissions.license_report === true &&
        scope.value === LicenseReportScope.INSTALLATION
          ? 'Your account does not have permission to read the installation license report.'
          : failure.code === Code.Unavailable
            ? 'The license report service is unavailable. Try refreshing later.'
            : failure.code === Code.DataLoss
              ? failure.rawMessage
              : failure.code === Code.ResourceExhausted
                ? 'License report request limit reached. Refresh after other requests finish.'
                : failure.code === Code.NotFound
                  ? 'License report is not available yet. Contact the installation administrator.'
                  : errorText(e)
    }
  } finally {
    if (!current.signal.aborted) loading.value = false
  }
}
watch(
  [scope, canReadReport, () => session.installationPermissions.license_report === true],
  () => {
    status.value = undefined
    workloads.value = []
    error.value = ''
    void refresh()
  },
  { immediate: true },
)
const poll = setInterval(() => {
  if (!loading.value) void refresh()
}, 15000)
const tick = setInterval(() => {
  clock.value = BigInt(Math.floor(Date.now() / 1000))
}, 1000)
onScopeDispose(() => {
  controller.abort()
  clearInterval(poll)
  clearInterval(tick)
})
</script>
<template>
  <div class="settings-page license-page">
    <p v-if="!canReadReport" class="settings-empty">
      Your account does not have permission to read the installation license report.
    </p>
    <section v-else class="panel stack settings-card" aria-labelledby="license-report-title">
      <header class="settings-card-header">
        <component :is="embedded ? 'h2' : 'h1'" id="license-report-title">
          Licensed capacity
        </component>
        <RefreshButton label="Refresh" severity="secondary" :loading="loading" @click="refresh" />
      </header>
      <div
        v-if="session.token"
        class="license-report-scopes"
        role="group"
        aria-label="License report scope"
      >
        <Button
          :label="`Namespace: ${session.namespace}`"
          :outlined="scope !== LicenseReportScope.NAMESPACE"
          :aria-pressed="scope === LicenseReportScope.NAMESPACE"
          @click="scope = LicenseReportScope.NAMESPACE"
        />
        <Button
          label="Installation (admin)"
          :outlined="scope !== LicenseReportScope.INSTALLATION"
          :aria-pressed="scope === LicenseReportScope.INSTALLATION"
          @click="scope = LicenseReportScope.INSTALLATION"
        />
      </div>
      <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
      <p v-if="loading && !status" class="settings-empty" role="status">Loading license report…</p>
      <template v-if="status">
        <Message v-if="stale" severity="warn" role="status">
          Showing the last known report. Current capacity and admission status are unknown.
        </Message>
        <Message v-else-if="expired" severity="warn">
          License expired. New jobs are blocked. Admitted jobs and inference continue.
        </Message>
        <Message v-else-if="status.renewalFailed" severity="warn">
          License renewal failed. The existing allowance remains valid until expiry.
        </Message>
        <dl class="license-metrics">
          <div>
            <dt>Shared installation allowance</dt>
            <dd>{{ capacityText(status.allowance?.capacity) }}</dd>
          </div>
          <div>
            <dt>
              {{ scope === LicenseReportScope.NAMESPACE ? 'Namespace' : 'Installation' }} reserved
            </dt>
            <dd>{{ capacityText(status.usage?.reserved) }}</dd>
          </div>
          <div>
            <dt>Observed Pod allocations</dt>
            <dd>{{ capacityText(status.usage?.allocated) }}</dd>
          </div>
        </dl>
        <dl class="license-report-facts">
          <div>
            <dt>License status</dt>
            <dd><StatusGlyph :value="reportState" :severity="reportSeverity" /></dd>
          </div>
          <div>
            <dt>New jobs</dt>
            <dd>
              {{
                stale
                  ? 'Unknown'
                  : !expired && status.admissionAllowed
                    ? 'Allowed within shared capacity'
                    : 'Blocked by license'
              }}
            </dd>
          </div>
          <div>
            <dt>Allowance expires</dt>
            <dd>
              {{
                status.allowance ? timestampText(status.allowance.expiresAtUnixSeconds) : 'Unknown'
              }}
            </dd>
          </div>
          <div>
            <dt>Last observed</dt>
            <dd>{{ timestampText(status.generatedAtUnixSeconds) }}</dd>
          </div>
          <div v-if="available">
            <dt>Available for reservation</dt>
            <dd>{{ available }}</dd>
          </div>
        </dl>
        <p v-if="scope === LicenseReportScope.NAMESPACE" class="muted">
          The allowance is shared. This report shows usage for <code>{{ session.namespace }}</code>.
          Installation-wide usage and availability require admin access.
        </p>
        <details class="license-report-notes">
          <summary>How capacity is counted</summary>
          <p>
            Reservations debit the license for admitted workloads, including startup, cleanup and
            serving rollout headroom. Pod allocations show accepted CPU and GPU limits for observed
            workers, including pending or terminating Pods. Controllers and snapshot preparation are
            excluded.
          </p>
          <p>
            Administrators can track historical capacity with the Operator’s Prometheus metrics by
            configuring scraping and retention.
          </p>
        </details>
      </template>
    </section>
    <section
      v-if="status"
      class="panel stack settings-card"
      aria-labelledby="license-workloads-title"
    >
      <header class="settings-card-header">
        <h2 id="license-workloads-title">Consuming workloads</h2>
      </header>
      <p v-if="!workloads.length" class="settings-empty">
        {{
          stale
            ? 'No workloads in the last known report. Current usage is unknown.'
            : 'No capacity reserved in this report.'
        }}
      </p>
      <div
        v-else
        class="settings-table-container license-workloads"
        role="region"
        aria-label="Workload reservations"
        tabindex="0"
      >
        <table class="settings-table">
          <thead>
            <tr>
              <th scope="col">Workload</th>
              <th scope="col">Reserved</th>
              <th scope="col">Pod allocations</th>
              <th scope="col">Workers</th>
              <th scope="col">State</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="w in workloads" :key="w.uid">
              <td>
                <strong>{{ w.name }}</strong>
                <small>{{ w.namespace }} · {{ w.kind }}</small>
                <small class="muted">UID {{ w.uid }}</small>
              </td>
              <td>{{ capacityText(w.reserved) }}</td>
              <td>{{ capacityText(w.allocated) }}</td>
              <td>
                {{ w.runningWorkers }} running / {{ w.allocatedWorkers }} allocated /
                {{ w.admittedWorkers }} admitted
                <small v-if="w.gatedWorkers || w.unresolvedWorkers">
                  {{ w.gatedWorkers }} gated · {{ w.unresolvedWorkers }} unresolved
                </small>
              </td>
              <td>
                <StatusGlyph
                  :value="w.closing ? 'Closing' : 'Reservation held'"
                  :severity="w.closing ? 'warn' : 'secondary'"
                />
                <small v-if="w.closing">Reservation retained</small>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>
    <LicenseActivationPanel
      v-if="canReadActivation"
      :key="`${scope}-${session.installationPermissions.license_activation === true}`"
      @confirmed="refresh"
    />
  </div>
</template>

<style scoped>
.license-report-scopes {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.license-report-scopes .p-button {
  max-width: 100%;
  overflow-wrap: anywhere;
}
.license-report-scopes :deep(.p-button-label) {
  min-width: 0;
  white-space: normal;
  text-align: left;
}
.license-metrics,
.license-report-facts {
  display: grid;
  gap: 10px;
  margin: 0;
}
.license-metrics {
  grid-template-columns: repeat(3, minmax(0, 1fr));
}
.license-metrics > div {
  background: var(--color-subtle);
  border: 1px solid var(--color-border);
  border-radius: 8px;
  padding: 13px;
}
.license-metrics dt,
.license-report-facts dt {
  color: var(--color-muted);
  font-size: 12px;
  font-weight: 600;
  margin-bottom: 5px;
}
.license-metrics dd,
.license-report-facts dd {
  margin: 0;
}
.license-metrics dd {
  color: var(--color-primary);
  font-size: 18px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
}
.license-report-facts {
  grid-template-columns: repeat(auto-fit, minmax(min(175px, 100%), 1fr));
  padding-block: 11px;
  border-block: 1px solid var(--color-border);
}
.license-report-notes summary {
  padding: 0;
}
.license-report-notes p {
  color: var(--color-muted);
  max-width: 80ch;
  margin: 8px 0 0;
}
.license-workloads table {
  min-width: 690px;
}
.license-workloads small {
  display: block;
}
@media (max-width: 620px) {
  .license-metrics {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>

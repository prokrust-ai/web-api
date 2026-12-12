<script setup lang="ts">
import FieldTree from './FieldTree.vue'
import UiIcon from './UiIcon.vue'
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import Button from 'primevue/button'
import Message from 'primevue/message'
import { catalog, options, errorText } from '../api'
import { identity, object, array, field, text } from '../resources'
import type {
  Resource,
  ConversionReportResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'

const props = defineProps<{ resource: Resource }>()
const report = shallowRef<ConversionReportResponse>(),
  error = ref(''),
  busy = ref(false),
  index = ref(0)
let controller = new AbortController(),
  manifestDigest = ''
const failed = computed(() => field(props.resource.status, 'phase') === 'Failed')
const details = computed(() => {
  try {
    // The verified report can contain integers outside JavaScript's safe range.
    // Leave quoted strings intact and retain numeric tokens as exact display text.
    const source = report.value?.reportJson || '{}'
    const display = source.replace(/"(?:[^"\\]|\\.)*"|-?\d+(?:\.\d+)?(?:e[+-]?\d+)?/gi, (token) =>
      token.startsWith('"') ? token : JSON.stringify(token),
    )
    return object(JSON.parse(display))
  } catch {
    return {}
  }
})
const nullCounts = computed(() => Object.entries(object(details.value.nullCounts)))
const diagnostics = computed(() => array(details.value.diagnostics))
const omittedColumns = computed(() => array(details.value.omittedColumns))
async function load(selected = 0) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  const signal = controller.signal
  const resource = identity(props.resource)
  const readFailure = failed.value
  try {
    if (!readFailure && !manifestDigest) {
      const files = await catalog.listTableSnapshotFiles(
        { ...resource, pageSize: 1 },
        options(signal),
      )
      if (signal.aborted) return
      manifestDigest = files.manifestDigest
      if (!manifestDigest) throw new Error('Snapshot has no published manifest.')
    }
    const expectedManifest = readFailure ? '' : manifestDigest
    const result = await catalog.getTableSnapshotConversionReport(
      { ...resource, manifestDigest: expectedManifest, reportIndex: selected },
      options(signal),
    )
    if (signal.aborted) return
    if (result.manifestDigest !== expectedManifest)
      throw new Error('Conversion report does not match the selected snapshot publication.')
    report.value = result
    index.value = selected
  } catch (e) {
    if (!signal.aborted) error.value = errorText(e)
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
watch(
  () => [props.resource.namespace, props.resource.name, props.resource.uid, failed.value],
  () => {
    controller.abort()
    controller = new AbortController()
    manifestDigest = ''
    report.value = undefined
    index.value = 0
    error.value = ''
    busy.value = false
  },
)
onScopeDispose(() => controller.abort())
</script>
<template>
  <section class="panel stack conversion-report" aria-label="Conversion report">
    <header class="report-header">
      <div>
        <h3><UiIcon name="book" :size="18" /> Conversion report</h3>
        <p>Normalization counts, omitted columns and source-row diagnostics for this snapshot.</p>
      </div>
      <Button
        label="Load conversion report"
        outlined
        severity="secondary"
        size="small"
        :loading="busy"
        @click="load(index)"
      />
    </header>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <p v-if="busy" role="status">Reading verified report…</p>
    <template v-if="report">
      <Message v-if="report.truncated" severity="info">
        Large reference or omission lists are shortened for display. Counts and diagnostics remain
        exact. The digest identifies the complete stored report.
      </Message>
      <dl class="report-metrics">
        <div v-if="details.rowCount !== undefined">
          <dt>Normalized rows</dt>
          <dd>{{ details.rowCount }}</dd>
        </div>
        <div v-if="details.workUnits !== undefined">
          <dt>Completed work units</dt>
          <dd>{{ details.completedWorkUnits }} / {{ details.workUnits }}</dd>
        </div>
        <div v-if="details.approximatedValues !== undefined">
          <dt>Approximate floating conversions</dt>
          <dd>{{ details.approximatedValues }}</dd>
        </div>
        <div v-if="details.omittedColumnCount !== undefined">
          <dt>Omitted source columns</dt>
          <dd>{{ details.omittedColumnCount }}</dd>
        </div>
      </dl>
      <section v-if="diagnostics.length" class="report-evidence">
        <h4>Source-row diagnostics</h4>
        <Message v-for="(diagnostic, i) in diagnostics" :key="i" severity="error">
          <strong>{{ field(diagnostic, 'code') }}</strong>
          <div>
            {{ field(diagnostic, 'objectKey')
            }}<template v-if="field(diagnostic, 'logicalRecord') !== undefined">
              · record {{ field(diagnostic, 'logicalRecord') }}</template
            ><template v-if="field(diagnostic, 'column')">
              · {{ field(diagnostic, 'column') }}</template
            >
          </div>
          <div>{{ field(diagnostic, 'message') }}</div>
        </Message>
      </section>
      <section v-if="nullCounts.length" class="report-evidence">
        <h4>Null counts by column</h4>
        <div class="report-table table-scroll" tabindex="0" role="group" aria-label="Null counts">
          <table class="preview-table">
            <thead>
              <tr>
                <th scope="col">Column</th>
                <th scope="col">Null values</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="[column, count] in nullCounts" :key="column">
                <td>{{ column }}</td>
                <td>{{ count }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>
      <section
        v-if="details.omittedColumnsTruncated || omittedColumns.length"
        class="report-evidence"
      >
        <h4>Omitted source columns</h4>
        <p v-if="details.omittedColumnsTruncated">
          Omitted-column examples are sampled. Unit reports retain the full per-file evidence.
        </p>
        <dl v-if="omittedColumns.length" class="report-omissions">
          <div v-for="(omitted, i) in omittedColumns" :key="i">
            <dt>{{ field(omitted, 'objectKey') }}</dt>
            <dd>{{ array(field(omitted, 'columns')).map(text).join(', ') }}</dd>
          </div>
        </dl>
      </section>
      <details class="report-provenance">
        <summary>Verified report fields</summary>
        <dl class="facts">
          <template v-if="details.normalizerVersion">
            <dt>Normalizer</dt>
            <dd>{{ details.normalizerVersion }}</dd>
          </template>
          <dt>Report digest</dt>
          <dd class="code">{{ report.reportDigest }}</dd>
        </dl>
        <FieldTree :value="details" label="Verified conversion report fields" />
      </details>
      <footer class="report-pager">
        <span role="status">Report {{ index + 1 }} of {{ report.totalReports }}</span>
        <div class="actions">
          <Button
            label="Previous report"
            severity="secondary"
            text
            size="small"
            :disabled="busy || index === 0"
            @click="load(index - 1)"
          />
          <Button
            label="Next report"
            outlined
            size="small"
            :disabled="busy || index + 1 >= report.totalReports"
            @click="load(index + 1)"
          />
        </div>
      </footer>
    </template>
  </section>
</template>

<style scoped>
.conversion-report {
  min-width: 0;
  gap: 14px;
  overflow-wrap: anywhere;
}
.report-header,
.report-pager {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 14px;
}
.report-header h3 {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 4px;
}
.report-header h3 .ui-icon {
  color: var(--color-primary);
}
.conversion-report p,
.report-pager > span {
  margin: 0;
  color: var(--color-muted);
  font-size: 13px;
}
.report-metrics {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 140px), 1fr));
  gap: 8px;
  margin: 0;
}
.report-metrics:empty {
  display: none;
}
.report-metrics > div,
.report-provenance {
  padding: 9px 11px;
  border: 1px solid var(--color-border);
  border-radius: 6px;
  background: var(--color-background);
}
.report-metrics dt,
.report-omissions dt {
  color: var(--color-muted);
  font-size: 12px;
}
.report-metrics dd {
  margin: 4px 0 0;
  font-size: 17px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.report-evidence,
.report-omissions {
  display: grid;
  gap: 8px;
  margin: 0;
}
.report-evidence h4 {
  margin: 0;
}
.report-omissions dd {
  margin: 3px 0 0;
}
.report-table {
  max-width: 100%;
  border: 1px solid var(--color-border);
  border-radius: 6px;
}
.report-provenance summary {
  color: var(--color-primary);
  cursor: pointer;
  font-weight: 600;
}
.report-pager {
  padding-top: 8px;
  border-top: 1px solid var(--color-border);
}
</style>

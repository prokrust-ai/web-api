<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Dialog from 'primevue/dialog'
import Button from 'primevue/button'
import UiIcon from './UiIcon.vue'
import type {
  PreviewColumn,
  PreviewRow,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { previewValue } from '../resources'
const props = defineProps<{ columns: PreviewColumn[]; rows: PreviewRow[]; rowOffset?: bigint }>()
const inspection = ref<{ value: string; row: string; column: string }>()
const showing = computed({
  get: () => !!inspection.value,
  set: (value) => {
    if (!value) inspection.value = undefined
  },
})
const sampleRows = computed(() =>
  props.rows.map((row, index) => ({
    ordinal: ((props.rowOffset ?? 0n) + BigInt(index) + 1n).toString(),
    cells: row.values.map((value, columnIndex) => ({
      isNull: value.isNull,
      value: value.isNull ? '' : previewValue(value, props.columns[columnIndex]?.dataType || ''),
    })),
  })),
)
watch(
  () => [props.rows, props.columns, props.rowOffset],
  () => (inspection.value = undefined),
)
</script>
<template>
  <div class="table-scroll preview-grid" tabindex="0" role="region" aria-label="Sample rows">
    <table class="preview-table">
      <thead>
        <tr>
          <th class="row-number" scope="col">Row</th>
          <th v-for="(column, i) in columns" :key="i" scope="col">
            <strong>{{ column.name }}</strong>
            <small
              ><code>{{ column.dataType }}</code
              >{{ column.nullable ? ' · nullable' : '' }}</small
            >
          </th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="row in sampleRows" :key="row.ordinal">
          <th class="row-number" scope="row">{{ row.ordinal }}</th>
          <td v-for="(cell, j) in row.cells" :key="j">
            <span v-if="cell.isNull" class="sample-null" aria-label="Null value">NULL</span>
            <template v-else>
              <span class="sample-cell-preview">{{
                cell.value.length > 160 ? cell.value.slice(0, 160) + '…' : cell.value
              }}</span>
              <Button
                v-if="cell.value.length > 160"
                label="Full value"
                :aria-label="
                  'Inspect full value at row ' + row.ordinal + ', column ' + columns[j]?.name
                "
                text
                size="small"
                @click="
                  inspection = {
                    value: cell.value,
                    row: row.ordinal,
                    column: columns[j]?.name || '',
                  }
                "
              >
                <template #icon><UiIcon name="fit" :size="13" /></template>
              </Button>
            </template>
          </td>
        </tr>
      </tbody>
    </table>
  </div>
  <Dialog
    v-model:visible="showing"
    modal
    header="Full sample value"
    :style="{ width: 'min(900px, calc(100vw - 24px))' }"
  >
    <p v-if="inspection" class="sample-value-label">
      Row {{ inspection.row }} · {{ inspection.column }}
    </p>
    <pre class="sample-value" tabindex="0" aria-label="Exact sample value">{{
      inspection?.value
    }}</pre>
    <template #footer><Button label="Close value" @click="showing = false" /></template>
  </Dialog>
</template>

<style scoped>
.preview-grid {
  min-width: 0;
  max-width: 100%;
  max-height: min(62vh, 520px);
  overflow: auto;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface);
}
.preview-grid:focus-visible,
.sample-value:focus-visible {
  outline: 2px solid var(--color-info);
  outline-offset: 2px;
}
.preview-grid .preview-table {
  width: max-content;
  min-width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  font-size: 13px;
}
.preview-grid th,
.preview-grid td {
  padding: 8px 11px;
  text-align: left;
  vertical-align: top;
  border-bottom: 1px solid var(--color-border);
  white-space: nowrap;
}
.preview-grid thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  color: var(--color-text);
  background: var(--color-background);
}
.preview-grid th strong,
.preview-grid th small {
  display: block;
  min-width: 0;
  max-width: 24rem;
  white-space: normal;
  overflow-wrap: anywhere;
}
.preview-grid th small {
  margin-top: 3px;
  color: var(--color-muted);
  font-size: 11px;
  font-weight: 400;
}
.preview-grid .row-number {
  position: sticky;
  left: 0;
  border-right: 1px solid var(--color-border);
  text-align: right;
  color: var(--color-muted);
  background: var(--color-background);
  font-size: 12px;
  font-weight: 500;
}
.preview-grid thead .row-number {
  z-index: 2;
}
.preview-grid tbody tr:hover td {
  background: var(--color-subtle);
}
.preview-grid tbody tr:last-child th,
.preview-grid tbody tr:last-child td {
  border-bottom: 0;
}
.sample-cell-preview,
.sample-value {
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
  font-size: 12px;
}
.sample-cell-preview {
  display: block;
  max-width: min(28rem, 70vw);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.sample-null {
  display: inline-block;
  border-radius: 4px;
  background: var(--color-subtle);
  color: var(--color-muted);
  padding: 1px 5px;
  font-size: 11px;
  font-weight: 600;
}
.preview-grid td .p-button {
  margin-top: 4px;
  padding-block: 3px;
}
.sample-value-label {
  margin: 0;
  color: var(--color-muted);
  font-size: 13px;
  overflow-wrap: anywhere;
}
.sample-value {
  max-height: 65dvh;
  max-width: 100%;
  overflow: auto;
  white-space: pre;
}
</style>

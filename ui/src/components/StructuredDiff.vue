<script setup lang="ts">
import { computed } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import { fieldChanges, displayValue } from '../object-draft'
const props = defineProps<{ before?: JsonObject; after: JsonObject; label?: string }>()
const changes = computed(() => fieldChanges(props.before || {}, props.after))
</script>
<template>
  <section
    :aria-label="label || (before ? 'Definition changes' : 'Definition summary')"
    class="structured-diff"
  >
    <p v-if="!changes.length" class="muted">No definition changes.</p>
    <table v-else class="diff-table">
      <thead>
        <tr>
          <th>Setting</th>
          <th v-if="before">Before</th>
          <th>{{ before ? 'After' : 'Value' }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="change in changes" :key="change.path">
          <th scope="row">{{ change.path }}</th>
          <td v-if="before">{{ displayValue(change.before) }}</td>
          <td>{{ displayValue(change.after) }}</td>
        </tr>
      </tbody>
    </table>
  </section>
</template>
<style scoped>
.structured-diff {
  min-width: 0;
  overflow-wrap: anywhere;
  font-size: 0.85rem;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  overflow: auto;
}
.diff-table {
  width: 100%;
  border-collapse: collapse;
  text-align: left;
}
.diff-table th,
.diff-table td {
  padding: 0.65rem;
  border-bottom: 1px solid var(--color-border);
  vertical-align: top;
}
.diff-table th {
  font-weight: 600;
}
.diff-table thead {
  background: var(--color-background);
  color: var(--color-muted);
  font-size: 0.75rem;
}
.diff-table tbody th {
  width: 30%;
}
.diff-table tbody td {
  font-family: ui-monospace, monospace;
  white-space: pre-wrap;
}
.diff-table tbody tr:last-child > * {
  border-bottom: 0;
}
.structured-diff > p {
  margin: 0;
  padding: 0.8rem;
}
</style>

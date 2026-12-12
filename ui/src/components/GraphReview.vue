<script setup lang="ts">
import { computed } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import type { GraphDraft, Relation } from '../relationships'
import { sameObject } from '../object-draft'
import GraphAdditionalFields from './GraphAdditionalFields.vue'
const props = defineProps<{ before?: GraphDraft; after: GraphDraft; label?: string }>()
const tableRows = computed(() =>
  [
    ...new Set([...Object.keys(props.after.tables), ...Object.keys(props.before?.tables || {})]),
  ].map((alias) => ({
    alias,
    current: props.after.tables[alias],
    previous: props.before?.tables[alias],
  })),
)
const relationRows = computed(() => [
  ...props.after.relations.map((current) => ({
    current,
    previous: props.before?.relations.find((r) => r.name === current.name),
  })),
  ...(props.before?.relations || [])
    .filter((previous) => !props.after.relations.some((r) => r.name === previous.name))
    .map((previous) => ({ current: undefined, previous })),
])
function change(current: unknown, previous: unknown) {
  if (!props.before) return ''
  return current === undefined
    ? 'Removed'
    : previous === undefined
      ? 'Added'
      : sameObject(current, previous)
        ? 'Unchanged'
        : 'Changed'
}
function endpoint(r: Relation) {
  return `${r.source.table}.${r.source.column} → ${r.destination.table}.${r.destination.column}`
}
function policy(r: Relation) {
  return r.missingDestination === 'Warning'
    ? 'Continue with warning'
    : r.missingDestination === 'Error'
      ? 'Fail snapshot'
      : r.missingDestination
}
function unknownFields(value: unknown, known: string[]): JsonObject {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
  return Object.fromEntries(
    Object.entries(value).filter(([key]) => !known.includes(key)),
  ) as JsonObject
}
function tableExtras(value: unknown): JsonObject {
  const extra = unknownFields(value, ['tableRef'])
  const ref = unknownFields((value as { tableRef?: unknown } | undefined)?.tableRef, ['name'])
  if (Object.keys(ref).length) extra.tableRef = ref
  return extra
}
function relationExtras(value?: Relation): JsonObject {
  const extra = unknownFields(value, ['name', 'source', 'destination', 'missingDestination'])
  for (const key of ['source', 'destination'] as const) {
    const fields = unknownFields(value?.[key], ['table', 'column'])
    if (Object.keys(fields).length) extra[key] = fields
  }
  return extra
}
const extraBefore = computed(() => unknownFields(props.before, ['tables', 'relations'])),
  extraAfter = computed(() => unknownFields(props.after, ['tables', 'relations']))
</script>
<template>
  <section class="graph-review" :aria-label="label || 'Graph definition review'">
    <section aria-label="Selected tables review">
      <h4>Selected tables ({{ Object.keys(after.tables).length }})</h4>
      <ul class="table-cards">
        <li v-for="row in tableRows" :key="row.alias">
          <div class="row-heading">
            <strong>{{ row.alias }}</strong><span v-if="before" class="change">{{
              change(row.current, row.previous)
            }}</span>
          </div>
          <span class="caption">Table resource</span
          ><span>{{ (row.current || row.previous)?.tableRef.name }}</span>
          <p
            v-if="
              row.current &&
              row.previous &&
              row.current.tableRef.name !== row.previous.tableRef.name
            "
            class="previous"
          >
            Previously: {{ row.previous.tableRef.name }}
          </p>
          <GraphAdditionalFields
            :before="before ? tableExtras(row.previous) : undefined"
            :after="tableExtras(row.current)"
          />
        </li>
      </ul>
    </section>
    <section aria-label="Relationships review">
      <h4>Relationships ({{ after.relations.length }})</h4>
      <p v-if="!relationRows.length" class="muted">No relationships.</p>
      <ol class="relation-cards">
        <li
          v-for="(row, index) in relationRows"
          :key="index"
          :aria-label="(row.current || row.previous)!.name"
        >
          <div class="row-heading">
            <strong>{{ (row.current || row.previous)!.name }}</strong><span
              v-if="before"
              class="change"
              >{{ change(row.current, row.previous) }}</span
            >
          </div>
          <div class="endpoints">
            <span
              >{{ (row.current || row.previous)!.source.table }}.{{
                (row.current || row.previous)!.source.column
              }}</span
            ><span aria-label="to">→</span
            ><span
              >{{ (row.current || row.previous)!.destination.table }}.{{
                (row.current || row.previous)!.destination.column
              }}</span
            >
          </div>
          <p class="policy">
            Unmatched-key policy: <strong>{{ policy((row.current || row.previous)!) }}</strong>
          </p>
          <div
            v-if="row.current && row.previous && !sameObject(row.current, row.previous)"
            class="previous"
          >
            <span>Previously: {{ endpoint(row.previous) }}</span
            ><span>Unmatched-key policy: {{ policy(row.previous) }}</span>
          </div>
          <GraphAdditionalFields
            :before="before ? relationExtras(row.previous) : undefined"
            :after="relationExtras(row.current)"
          />
        </li>
      </ol>
      <p class="muted">
        Fail snapshot rejects unmatched keys when a GraphSnapshot is built. Continue with warning
        omits unmatched edges and records diagnostics.
      </p>
    </section>
    <GraphAdditionalFields :before="before ? extraBefore : undefined" :after="extraAfter" />
  </section>
</template>
<style scoped>
.graph-review,
.graph-review section {
  min-width: 0;
  display: grid;
  gap: 12px;
}
h4,
p {
  margin: 0;
}
.table-cards,
.relation-cards {
  list-style: none;
  padding: 0;
  margin: 0;
  display: grid;
  gap: 10px;
  min-width: 0;
}
.table-cards {
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr));
}
li {
  min-width: 0;
  border: 1px solid var(--p-content-border-color);
  border-radius: 7px;
  padding: 14px;
  display: grid;
  gap: 8px;
  overflow-wrap: anywhere;
}
.row-heading {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
}
.row-heading strong {
  min-width: 0;
}
.change {
  font-size: 12px;
  color: var(--p-text-muted-color);
  white-space: nowrap;
}
.caption {
  font-size: 12px;
  color: var(--p-text-muted-color);
}
.endpoints {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  gap: 12px;
  align-items: start;
}
.policy,
.previous {
  font-size: 13px;
}
.previous {
  display: grid;
  gap: 6px;
  color: var(--p-text-muted-color);
  border-top: 1px solid var(--p-content-border-color);
  padding-top: 8px;
}
@media (max-width: 600px) {
  .endpoints {
    grid-template-columns: minmax(0, 1fr);
    gap: 5px;
  }
}
</style>

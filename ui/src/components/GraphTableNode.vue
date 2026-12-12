<script setup lang="ts">
import { Handle, Position, type NodeProps } from '@vue-flow/core'
import type { CanvasTable } from '../graph-canvas'
import { handleId } from '../graph-canvas'
import UiIcon from './UiIcon.vue'
const props = defineProps<NodeProps<CanvasTable>>()
</script>
<template>
  <section class="table-card" :aria-label="'Table ' + id" :data-table-alias="id">
    <header class="table-card-header" title="Drag this header to move the table">
      <div class="table-card-title">
        <UiIcon name="data" /><strong :title="data.title || data.alias">{{
          data.title || data.alias
        }}</strong>
      </div>
      <small v-if="data.resourceName !== (data.title || data.alias)" :title="data.resourceName">{{
        data.resourceName
      }}</small>
      <span v-if="(data.title || data.alias) !== data.alias" class="alias" :title="data.alias"
        >Alias: {{ data.alias }}</span
      >
    </header>
    <div
      v-for="column in data.columns"
      :key="column.name"
      class="table-column"
      :class="{
        'active-source': data.selectedSource === column.name,
        'active-target': data.selectedTarget === column.name,
      }"
    >
      <Handle
        v-if="column.name === data.primaryKey && column.semanticType === 'Id'"
        :id="handleId('target', column.name)"
        type="target"
        :position="Position.Left"
        class="target-handle nodrag"
        :connectable="!data.disabled"
        :is-connectable-start="false"
        :aria-label="'Primary key ' + id + '.' + column.name"
        role="button"
        :tabindex="data.disabled ? -1 : 0"
        @keydown.enter.prevent="data.link(column.name)"
        @keydown.space.prevent="data.link(column.name)"
        @click.stop="data.link(column.name)"
        ><UiIcon name="key"
      /></Handle>
      <span v-if="column.name === data.primaryKey" class="pk-label" title="Primary key">PK</span>
      <div class="column-caption">
        <code :title="column.name">{{ column.name }}</code>
        <small :title="column.physicalType + ' · ' + column.semanticType">{{
          column.physicalType === 'TimestampNanosecondUtc' ? 'Time' : column.physicalType
        }}</small>
      </div>
      <button
        v-if="column.semanticType !== 'Id' && !data.previewOnlyColumns.includes(column.name)"
        type="button"
        class="make-id nodrag"
        :aria-label="'Make ' + id + '.' + column.name + ' Id'"
        :disabled="data.disabled || !['Int64', 'Utf8'].includes(column.physicalType)"
        @click.stop="data.repair(column.name)"
      >
        Make Id
      </button>
      <Handle
        v-else-if="column.semanticType === 'Id'"
        :id="handleId('source', column.name)"
        type="source"
        :position="Position.Right"
        class="source-handle nodrag"
        :connectable="!data.disabled"
        :is-connectable-end="false"
        :aria-label="'Link from ' + id + '.' + column.name"
        role="button"
        :tabindex="data.disabled ? -1 : 0"
        @keydown.enter.prevent="data.link(column.name)"
        @keydown.space.prevent="data.link(column.name)"
        @click.stop="data.link(column.name)"
        ><UiIcon name="arrow"
      /></Handle>
    </div>
    <button
      type="button"
      class="expand-columns nodrag"
      :disabled="data.disabled"
      :aria-expanded="data.expanded"
      :aria-label="'Show compatible columns for ' + id"
      :title="data.expanded ? 'Show key candidates' : 'Show compatible columns'"
      @click.stop="data.expand()"
    >
      <span>{{
        data.expanded
          ? 'Show key candidates'
          : data.columns.length + ' of ' + data.columnCount + ' columns'
      }}</span>
      <UiIcon name="down" />
    </button>
  </section>
</template>
<style scoped>
.table-card {
  width: 214px;
  background: var(--graph-surface);
  border: 1px solid var(--graph-border);
  border-radius: 7px;
  color: var(--color-text, #182131);
  box-shadow: 0 2px 0 var(--graph-border);
  font-size: 12px;
  overflow: visible;
}
.table-card-header {
  padding: 9px 11px;
  display: grid;
  gap: 3px;
  min-height: 38px;
  align-content: center;
  border-bottom: 1px solid var(--graph-border);
  cursor: grab;
  color: var(--graph-primary);
  background: var(--graph-subtle);
  border-radius: 6px 6px 0 0;
}
.table-card-title {
  display: flex;
  align-items: center;
  gap: 8px;
}
.table-card-title strong {
  font-size: 13px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.table-card-header small,
.alias {
  font-size: 11px;
  color: var(--graph-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.alias {
  font-family: monospace;
}
.table-column {
  position: relative;
  min-height: 35px;
  padding: 6px 11px;
  display: flex;
  align-items: center;
  gap: 5px;
}
.table-column.active-source {
  background: color-mix(in srgb, var(--graph-accent) 10%, var(--graph-surface));
  color: var(--graph-link-text);
}
.table-column.active-target:not(.active-source) {
  background: var(--graph-subtle);
}
.column-caption {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-width: 0;
  flex: 1;
  gap: 4px;
}
.column-caption code {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.column-caption small {
  font-size: 11px;
  color: var(--graph-muted);
}
.pk-label {
  background: var(--graph-subtle);
  border: 1px solid var(--graph-border);
  color: var(--graph-primary);
  border-radius: 4px;
  padding: 2px 4px;
  font-size: 11px;
}
.table-card .source-handle,
.table-card .target-handle {
  position: absolute;
  top: 50%;
  width: 20px;
  height: 20px;
  border: 1px solid var(--graph-border);
  background: var(--graph-surface);
  color: var(--graph-primary);
  border-radius: 4px;
  display: grid;
  place-items: center;
  cursor: crosshair;
}
.table-card .source-handle {
  right: 0;
  transform: translate(50%, -50%);
}
.table-card .target-handle {
  left: 0;
  transform: translate(-50%, -50%);
}
.table-card :deep(.vue-flow__handle-connecting),
.table-card .source-handle:hover,
.table-card .target-handle:hover {
  background: var(--graph-subtle);
}
.make-id {
  font-size: 11px;
  border: 1px solid var(--graph-border);
  background: color-mix(in srgb, var(--color-rust, #d34516) 10%, var(--graph-surface));
  color: var(--graph-alert-text);
  padding: 3px 4px;
  border-radius: 4px;
  cursor: pointer;
  white-space: nowrap;
}
.expand-columns {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px;
  width: 100%;
  padding: 6px 11px;
  color: var(--graph-muted);
  font-size: 11px;
  text-align: left;
  background: transparent;
  border: 0;
  border-top: 1px solid var(--graph-border);
  border-radius: 0 0 6px 6px;
  cursor: pointer;
}
.expand-columns:hover {
  background: var(--graph-subtle);
  color: var(--graph-primary);
}
.make-id:disabled,
.expand-columns:disabled {
  cursor: default;
  opacity: 0.6;
}
.make-id:focus-visible,
.expand-columns:focus-visible,
.table-card .source-handle:focus-visible,
.table-card .target-handle:focus-visible {
  outline: 2px solid var(--graph-primary);
  outline-offset: 2px;
}
</style>

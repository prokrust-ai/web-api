<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, watch, useId, onMounted, onScopeDispose } from 'vue'
import { VueFlow, useVueFlow, MarkerType, type Node, type Connection } from '@vue-flow/core'
import '@vue-flow/core/dist/style.css'
import GraphTableNode from './GraphTableNode.vue'
import GraphLiveEdge from './GraphLiveEdge.vue'
import UiIcon from './UiIcon.vue'
import {
  arrangeNodes,
  endpointFromHandle,
  handleId,
  stablePositions,
  liveCurve,
  tableTitle,
  type CanvasTable,
} from '../graph-canvas'
import {
  applyRelationship,
  columns,
  displayedColumns,
  primary,
  tableFor,
  type Endpoint,
  type GraphDraft,
} from '../relationships'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  name: string
  draft: GraphDraft
  tables: Resource[]
  disabled?: boolean
  selected?: number
  interacting?: boolean
}>()
const emit = defineEmits<{
  select: [index: number]
  link: [table: string, column: string]
  connect: [source: Endpoint, destination: Endpoint]
  repair: [table: string, column: string]
}>()
const flowId = 'graph-canvas-' + useId()
const { fitView, zoomIn, zoomOut, viewport, updateNodeInternals, getNodes, endConnection } =
  useVueFlow(flowId)
function cancelDrag(event: KeyboardEvent) {
  if (event.key === 'Escape') endConnection()
}
onMounted(() => document.addEventListener('keydown', cancelDrag))
onScopeDispose(() => document.removeEventListener('keydown', cancelDrag))
const nodes = shallowRef<Node<CanvasTable>[]>([]),
  expanded = ref<Record<string, boolean>>({}),
  arranging = ref(false),
  notice = ref(''),
  initialized = ref(false)
let layoutRevision = 0
const selectedRelation = computed(() =>
  props.selected === undefined ? undefined : props.draft.relations[props.selected],
)
function sync() {
  const positions = stablePositions(
    Object.keys(props.draft.tables),
    new Map(nodes.value.map((n) => [n.id, n.position])),
  )
  nodes.value = Object.keys(props.draft.tables).map((alias) => {
    const table = tableFor(props.draft, props.tables, alias)
    const schema = columns(table)
    const visible = displayedColumns(props.draft, props.tables, alias, expanded.value[alias])
    // Existing linked endpoints remain visible even if a later Table edit invalidates eligibility.
    const linked = new Set(
      props.draft.relations.flatMap((r) => [
        ...(r.source.table === alias ? [r.source.column] : []),
        ...(r.destination.table === alias ? [r.destination.column] : []),
      ]),
    )
    const candidates = new Set(visible.map((column) => column.name))
    visible.push(
      ...schema.filter((column) => linked.has(column.name) && !candidates.has(column.name)),
    )
    const preview = schema
      .filter((column) => !candidates.has(column.name) && !linked.has(column.name))
      .slice(0, Math.max(0, 4 - visible.length))
    return {
      id: alias,
      type: 'table',
      position: positions.get(alias)!,
      zIndex: 2,
      draggable: !props.disabled,
      connectable: !props.disabled,
      data: {
        alias,
        title: tableTitle(table),
        resourceName: table?.name || props.draft.tables[alias]!.tableRef.name,
        columns: [...visible, ...preview],
        columnCount: schema.length,
        previewOnlyColumns: preview.map((column) => column.name),
        primaryKey: primary(table)?.name,
        selectedSource:
          selectedRelation.value?.source.table === alias
            ? selectedRelation.value.source.column
            : undefined,
        selectedTarget:
          selectedRelation.value?.destination.table === alias
            ? selectedRelation.value.destination.column
            : undefined,
        expanded: !!expanded.value[alias],
        disabled: !!props.disabled,
        link: (column: string) => emit('link', alias, column),
        repair: (column: string) => emit('repair', alias, column),
        expand: () => {
          expanded.value = { ...expanded.value, [alias]: !expanded.value[alias] }
        },
      },
    }
  })
  void nextTick(() => updateNodeInternals(nodes.value.map((n) => n.id)))
}
watch(
  [
    () => props.draft.tables,
    () => props.tables,
    () => props.draft.relations,
    () => props.disabled,
    () => props.selected,
    expanded,
  ],
  sync,
  { deep: true, immediate: true },
)
const edges = computed(() =>
  props.draft.relations.map((r, i) => ({
    id: String(i),
    type: 'live',
    source: r.source.table,
    target: r.destination.table,
    sourceHandle: handleId('source', r.source.column),
    targetHandle: handleId('target', r.destination.column),
    selected: i === props.selected,
    zIndex: 0,
    markerEnd: {
      type: MarkerType.ArrowClosed,
      color: i === props.selected ? 'var(--selected-edge-color)' : 'var(--edge-color)',
      width: 12,
      height: 12,
    },
    data: { index: i },
  })),
)
function endpoints(c: Connection) {
  const source = endpointFromHandle(c.source, c.sourceHandle, 'source'),
    target = endpointFromHandle(c.target, c.targetHandle, 'target')
  return source && target ? { source, target } : undefined
}
function valid(c: Connection & { id?: string }) {
  if (props.disabled) return false
  const e = endpoints(c)
  return (
    !!e &&
    !applyRelationship(
      { ...props.draft, relations: [...props.draft.relations] },
      props.tables,
      e.source,
      e.target,
      c.id !== undefined && /^\d+$/.test(c.id) ? Number(c.id) : undefined,
    ).length
  )
}
function connect(c: Connection) {
  const e = endpoints(c)
  if (!e || !valid(c)) {
    notice.value = 'Choose an unused Id source and compatible destination primary key.'
    return
  }
  emit('connect', e.source, e.target)
  notice.value = 'Relationship added to the draft.'
}
function fitGraph() {
  return fitView({ padding: 0.18, minZoom: 0.25, maxZoom: 1, duration: 0 })
}
async function layout() {
  if (arranging.value || props.disabled || !nodes.value.length) return
  const revision = ++layoutRevision
  arranging.value = true
  notice.value = ''
  const ids = nodes.value.map((n) => n.id).join('\0')
  try {
    const sizes = getNodes.value.map((n) => ({
      id: n.id,
      width: n.dimensions.width || 214,
      height: n.dimensions.height || 200,
    }))
    const positions = await arrangeNodes(sizes, props.draft)
    if (revision !== layoutRevision || ids !== nodes.value.map((n) => n.id).join('\0')) return
    nodes.value = nodes.value.map((n) => ({ ...n, position: positions[n.id]! }))
    await nextTick()
    await fitGraph()
  } catch {
    notice.value =
      'Automatic layout unavailable. Tables remain movable; your Graph draft is unchanged.'
  } finally {
    if (revision === layoutRevision) arranging.value = false
  }
}
function initialLayout() {
  if (initialized.value || !nodes.value.length) return
  initialized.value = true
  if (!props.interacting && !props.disabled) void layout()
  else void fitGraph()
}
// User drag wins over a pending asynchronous layout; later schema/status updates never arrange nodes.
function moved() {
  layoutRevision++
  arranging.value = false
}
watch(
  () => props.interacting,
  (value) => {
    if (value) moved()
  },
)
watch(
  () => props.disabled,
  (value) => {
    if (value) moved()
  },
)
defineExpose({
  positions: () => Object.fromEntries(nodes.value.map((n) => [n.id, { ...n.position }])),
})
</script>
<template>
  <div
    class="graph-canvas-shell"
    role="region"
    aria-label="Relationship diagram"
    @pointerdown.capture="moved"
  >
    <div v-if="name" class="canvas-label"><UiIcon name="graph" /> {{ name }}</div>
    <VueFlow
      :id="flowId"
      v-model:nodes="nodes"
      :edges="edges"
      :min-zoom="0.2"
      :max-zoom="2"
      :delete-key-code="null"
      :nodes-draggable="!disabled"
      :nodes-connectable="!disabled"
      :edges-updatable="false"
      :is-valid-connection="valid"
      :connect-on-click="false"
      :zoom-on-double-click="false"
      :elevate-edges-on-select="false"
      @nodes-initialized="initialLayout"
      @node-drag-start="moved"
      @connect="connect"
      @edge-click="({ edge }) => emit('select', Number(edge.id))"
    >
      <template #node-table="node"><GraphTableNode v-bind="node" /></template>
      <template #edge-live="edge"><GraphLiveEdge v-bind="edge" /></template>
      <template #connection-line="line"
        ><path
          :d="liveCurve({ x: line.sourceX, y: line.sourceY }, { x: line.targetX, y: line.targetY })"
          fill="none"
          stroke="var(--selected-edge-color)"
          stroke-width="2"
          stroke-dasharray="5 4"
          data-testid="graph-drag-preview"
      /></template>
    </VueFlow>
    <div class="canvas-tools" aria-label="Graph canvas controls">
      <button type="button" aria-label="Zoom out" @click="zoomOut()">
        <UiIcon name="minus" />
      </button>
      <span class="zoom-position">{{ Math.round(viewport.zoom * 100) }}%</span>
      <button type="button" aria-label="Zoom in" @click="zoomIn()"><UiIcon name="plus" /></button>
      <button type="button" class="canvas-tool-divider" @click="fitGraph">
        <UiIcon name="fit" /> Fit graph
      </button>
      <button
        type="button"
        class="canvas-tool-divider"
        :disabled="disabled || arranging"
        @click="layout"
      >
        {{ arranging ? 'Arranging…' : 'Auto layout' }}
      </button>
    </div>
    <p class="canvas-note">Source Id → destination primary key</p>
    <p v-if="notice" class="canvas-notice" role="status">{{ notice }}</p>
  </div>
</template>
<style scoped>
.graph-canvas-shell {
  --edge-color: #74839a;
  --selected-edge-color: var(--color-info);
  height: clamp(390px, 52vh, 680px);
  min-width: 0;
  position: relative;
  border: 1px solid var(--graph-border);
  border-radius: 8px;
  background-color: color-mix(in srgb, var(--color-background) 75%, var(--graph-surface));
  background-image: radial-gradient(var(--graph-border) 0.9px, transparent 0.9px);
  background-size: 17px 17px;
  overflow: hidden;
}
.dark .graph-canvas-shell {
  --edge-color: #a4b2c7;
  --selected-edge-color: var(--color-accent);
}
.canvas-label {
  display: flex;
  align-items: center;
  gap: 8px;
  position: absolute;
  top: 14px;
  left: 15px;
  right: 15px;
  z-index: 4;
  color: var(--graph-muted);
  font-size: 11px;
  overflow-wrap: anywhere;
  pointer-events: none;
}
.canvas-tools {
  position: absolute;
  left: 15px;
  bottom: 15px;
  z-index: 5;
  display: flex;
  align-items: center;
  border: 1px solid var(--graph-border);
  background: var(--graph-surface);
  color: var(--graph-muted);
  border-radius: 6px;
  max-width: calc(100% - 30px);
  flex-wrap: wrap;
  overflow: hidden;
}
.canvas-tools button,
.zoom-position {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  border: 0;
  background: transparent;
  color: inherit;
  font-size: 11px;
  padding: 6px 9px;
  min-height: 30px;
}
.canvas-tools button {
  cursor: pointer;
}
.canvas-tools button:hover {
  background: var(--graph-subtle);
  color: var(--graph-primary);
}
.canvas-tools button:disabled {
  cursor: default;
  opacity: 0.65;
}
.canvas-tools button:focus-visible {
  outline: 2px solid var(--graph-primary);
  outline-offset: -2px;
}
.canvas-tools .canvas-tool-divider {
  border-left: 1px solid var(--graph-border);
}
.zoom-position {
  font-variant-numeric: tabular-nums;
}
.canvas-note {
  position: absolute;
  bottom: 16px;
  right: 15px;
  font-size: 11px;
  color: var(--graph-muted);
  margin: 0;
  pointer-events: none;
}
.canvas-notice {
  position: absolute;
  pointer-events: none;
  bottom: 60px;
  left: 15px;
  right: 15px;
  font-size: 12px;
  background: var(--graph-subtle);
  color: var(--graph-primary);
  border-radius: 5px;
  padding: 8px;
  margin: 0;
  z-index: 5;
}
.graph-canvas-shell :deep(.vue-flow__node-table) {
  padding: 0;
  border: 0;
  background: none;
}
.graph-canvas-shell :deep(.vue-flow__edge.selected) {
  filter: none;
}
.graph-canvas-shell :deep(.vue-flow__handle-valid) {
  outline: 3px solid var(--graph-primary);
  background: var(--graph-subtle) !important;
}
.graph-canvas-shell :deep(.vue-flow__node:focus-visible) {
  outline: 2px solid var(--graph-primary);
}
.graph-canvas-shell :deep(.vue-flow__pane) {
  cursor: grab;
}
@media (max-width: 600px) {
  .graph-canvas-shell {
    height: 440px;
  }
  .canvas-note {
    bottom: 8px;
    left: 15px;
    right: auto;
  }
  .canvas-tools {
    bottom: 29px;
  }
  .canvas-notice {
    bottom: 71px;
  }
}
</style>

<script setup lang="ts">
import { computed } from 'vue'
import { BaseEdge, type EdgeProps } from '@vue-flow/core'
import { liveCurve } from '../graph-canvas'
const props = defineProps<EdgeProps>()
const path = computed(() =>
  liveCurve(
    { x: props.sourceX, y: props.sourceY },
    { x: props.targetX, y: props.targetY },
    props.source === props.target,
  ),
)
</script>
<template>
  <BaseEdge
    :id="id"
    :path="path"
    :marker-end="markerEnd"
    :interaction-width="20"
    :style="{
      stroke: selected ? 'var(--selected-edge-color)' : 'var(--edge-color)',
      strokeWidth: selected ? 2.5 : 1.8,
    }"
    :data-testid="'graph-edge-' + id"
  />
</template>

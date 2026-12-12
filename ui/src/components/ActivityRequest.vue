<script setup lang="ts">
import { computed, ref, shallowRef, watch, onScopeDispose, useId } from 'vue'
import Button from 'primevue/button'
import Message from 'primevue/message'
import ActivityRow from './ActivityRow.vue'
import { catalog, options, errorText } from '../api'
import type {
  ActivityNode,
  ActivityReference,
  GetActivityResponse,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'

const props = defineProps<{
  rootRef: { namespace: string; kind: string; name: string; uid: string }
  activityKey: string
  initial?: ActivityNode
  visible: boolean
  selected?: ActivityReference
  refresh: number
}>()
const emit = defineEmits<{
  observed: [node: ActivityNode]
  inspect: [reference: ActivityReference, trigger: HTMLElement]
}>()
const viewId = useId()
const tree = shallowRef<GetActivityResponse>()
const busy = ref(false),
  error = ref(''),
  tick = ref(0)
const root = computed(
  () =>
    tree.value?.nodes.find(
      (node) =>
        node.resourceRef?.uid === props.rootRef.uid &&
        node.resourceRef?.kind === props.rootRef.kind,
    ) || props.initial,
)
watch(
  root,
  (node) => {
    if (node) emit('observed', node)
  },
  { immediate: true },
)
const nodeMap = computed(
  () =>
    new Map((tree.value?.nodes || (root.value ? [root.value] : [])).map((node) => [node.id, node])),
)
const outgoing = computed(() => {
  const map = new Map<string, GetActivityResponse['edges']>()
  for (const edge of tree.value?.edges || []) {
    const edges = map.get(edge.from) || []
    edges.push(edge)
    map.set(edge.from, edges)
  }
  for (const edges of map.values()) {
    edges.sort(
      (a, b) =>
        Number(a.label === '$graph') - Number(b.label === '$graph') ||
        a.label.localeCompare(b.label) ||
        a.to.localeCompare(b.to),
    )
  }
  return map
})
const sharedTables = computed(() => {
  const dependencies = new Map<string, string>()
  if (root.value?.resourceRef?.kind !== 'SnapshotPreparation') return dependencies
  for (const edge of outgoing.value.get(root.value.id) || []) {
    if (
      nodeMap.value.get(edge.to)?.resourceRef?.kind === 'TableSnapshot' &&
      !dependencies.has(edge.to)
    )
      dependencies.set(
        edge.to,
        `${viewId}-${encodeURIComponent(edge.to)}-${encodeURIComponent(edge.label)}-${edge.kind}`,
      )
  }
  return dependencies
})
const controller = new AbortController()
let timer: ReturnType<typeof setTimeout> | undefined,
  pages = 1
async function load(more = false) {
  if (busy.value) return
  busy.value = true
  try {
    let token = more ? tree.value?.nextPageToken || '' : ''
    const nodes = more ? [...tree.value!.nodes] : [],
      edges = more ? [...tree.value!.edges] : []
    let result: GetActivityResponse | undefined
    for (let page = 0; page < (more ? 1 : pages); page++) {
      result = await catalog.getActivity(
        { rootRef: props.rootRef, pageSize: 200, pageToken: token },
        options(controller.signal),
      )
      if (controller.signal.aborted) return
      nodes.push(...result.nodes)
      edges.push(...result.edges)
      token = result.nextPageToken
      if (!token) break
    }
    if (result)
      tree.value = {
        ...result,
        nodes: [...new Map(nodes.map((node) => [node.id, node])).values()],
        edges: [
          ...new Map(
            edges.map((edge) => [
              JSON.stringify([edge.from, edge.to, edge.kind, edge.label]),
              edge,
            ]),
          ).values(),
        ],
      }
    if (more) pages++
    tick.value++
    error.value = ''
  } catch (cause) {
    if (!controller.signal.aborted) error.value = errorText(cause)
  } finally {
    if (!controller.signal.aborted) busy.value = false
  }
}
function schedule() {
  timer = setTimeout(async () => {
    await load()
    if (!controller.signal.aborted) schedule()
  }, 5000)
}
watch(
  () => props.refresh,
  () => void load(),
  { immediate: true },
)
schedule()
onScopeDispose(() => {
  controller.abort()
  if (timer) clearTimeout(timer)
})
</script>
<template>
  <article class="activity-request">
    <ActivityRow
      v-if="root"
      :node="root"
      :nodes="nodeMap"
      :outgoing="outgoing"
      :path="[]"
      :row-key="activityKey"
      :root-key="activityKey"
      :view-id="viewId"
      :shared-tables="sharedTables"
      :selected="selected"
      :visible="visible"
      :refresh="tick"
      @inspect="(reference, trigger) => emit('inspect', reference, trigger)"
    />
    <p v-else role="status">Loading {{ rootRef.kind }}/{{ rootRef.name }}…</p>
    <Message v-if="error" severity="warn">{{ error }} Last observed rows remain visible.</Message>
    <Message v-if="tree?.incomplete" severity="warn"
      >Additional descendants exceed this bounded view. Inspect the relevant resource for more
      details.</Message
    >
    <Button
      v-if="tree?.nextPageToken"
      label="Load more dependencies"
      text
      :disabled="busy"
      @click="load(true)"
    />
  </article>
</template>
<style scoped>
.activity-request {
  border: 1px solid var(--p-content-border-color);
  border-radius: var(--p-border-radius-lg);
  overflow: hidden;
  background: var(--p-content-background);
}
</style>

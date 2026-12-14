<script setup lang="ts">
import { computed, onMounted, onScopeDispose, ref, watch } from 'vue'
import Button from 'primevue/button'
import Select from 'primevue/select'
import Message from 'primevue/message'
import RefreshButton from '../RefreshButton.vue'
import StatusGlyph from '../StatusGlyph.vue'
import { options, session, errorText } from '../../api'
import { randomId } from '../../random-id'

const props = defineProps<{ kind: string; name: string; uid: string }>()
type Target = { podUid: string; podName: string; containerName: string }
type Capture = {
  metadata: { name: string; uid: string }
  spec: { mode: string; durationSeconds: number }
  status?: {
    phase: string
    reason?: string
    message?: string
    artifact?: { mediaType: string }
    flamegraph?: unknown
    identity?: { podName: string; containerName: string; imageId: string }
    startedAt?: string
    finishedAt?: string
  }
}
type Flame = { names: string[]; levels: { values: (string | number)[] }[]; total: string | number }
const captures = ref<Capture[]>([]),
  targets = ref<Target[]>([]),
  selected = ref<Target>(),
  mode = ref('Cpu'),
  duration = ref(30),
  busy = ref(false),
  error = ref(''),
  flame = ref<Flame>(),
  search = ref(''),
  focused = ref('')
const scope = new AbortController()
const terminal = new Set(['Ready', 'Partial', 'Failed', 'Unsupported', 'Cancelled'])
const capabilities = ref<{ cpu?: boolean; cuda?: boolean }>()
const modes = computed(() => [
  ...(capabilities.value?.cpu ? ['Cpu'] : []),
  ...(capabilities.value?.cuda && props.kind === 'TrainingRun' ? ['Cuda'] : []),
])
onMounted(async () => {
  try {
    const response = await fetch('/ui/config/performance.json', { signal: scope.signal })
    const flags = response.ok ? await response.json() : null
    capabilities.value = { cpu: flags?.cpu === true, cuda: flags?.cuda === true }
  } catch {
    if (!scope.signal.aborted) capabilities.value = {}
  }
})
async function call<T>(operation: string, body: object): Promise<T> {
  const epoch = session.epoch,
    namespace = session.namespace
  const opts = options(scope.signal)
  const response = await fetch(`/prokrust.performance.v1.PerformanceService/${operation}`, {
    method: 'POST',
    headers: {
      ...Object.fromEntries(new Headers(opts.headers)),
      'Content-Type': 'application/json',
    },
    credentials: 'same-origin',
    signal: opts.signal,
    body: JSON.stringify({ namespace, ...body }),
  })
  const value = await response.json()
  if (epoch !== session.epoch || namespace !== session.namespace)
    throw new Error('Workspace context changed.')
  if (!response.ok) throw new Error(value.message || 'Performance capture request failed.')
  return value as T
}
const targetRef = () => ({ kind: props.kind, name: props.name, uid: props.uid })
async function refresh() {
  const epoch = session.epoch
  const [history, active] = await Promise.allSettled([
    call<{ items: Capture[] }>('List', { targetRef: targetRef() }),
    modes.value.includes('Cpu')
      ? call<{ targets: Target[] }>('Targets', { targetRef: targetRef() })
      : Promise.resolve({ targets: [] }),
  ])
  if (scope.signal.aborted || epoch !== session.epoch) return
  if (history.status === 'fulfilled') captures.value = history.value.items.reverse()
  targets.value = active.status === 'fulfilled' ? active.value.targets : []
  if (
    !targets.value.some(
      (target) =>
        target.podUid === selected.value?.podUid &&
        target.containerName === selected.value?.containerName,
    )
  )
    selected.value = targets.value[0]
  error.value =
    history.status === 'rejected'
      ? errorText(history.reason)
      : active.status === 'rejected'
        ? errorText(active.reason)
        : ''
}
async function start() {
  if (!modes.value.includes(mode.value) || (mode.value === 'Cpu' && !selected.value)) return
  busy.value = true
  try {
    const target = mode.value === 'Cpu' ? selected.value : undefined
    await call('Create', {
      name: `capture-${randomId()}`,
      spec: {
        workspaceUid: '',
        targetRef: {
          ...targetRef(),
          ...(target ? { podUid: target.podUid, containerName: target.containerName } : {}),
        },
        mode: mode.value,
        durationSeconds: duration.value,
        sampleRateHz: 49,
        ...(mode.value === 'Cuda' ? { trigger: { firstStep: 1, stepCount: 8 } } : {}),
      },
    })
    await refresh()
  } catch (cause) {
    error.value = errorText(cause)
  } finally {
    busy.value = false
  }
}
async function cancel(c: Capture) {
  if (!modes.value.includes(c.spec.mode)) return
  try {
    await call('Cancel', { name: c.metadata.name, uid: c.metadata.uid })
    await refresh()
  } catch (cause) {
    error.value = errorText(cause)
  }
}
async function view(c: Capture) {
  try {
    const result = await call<{ flamegraph: Flame }>('View', {
      name: c.metadata.name,
      uid: c.metadata.uid,
    })
    flame.value = result.flamegraph
    focused.value = ''
  } catch (cause) {
    error.value = errorText(cause)
  }
}
async function download(c: Capture) {
  try {
    const epoch = session.epoch,
      namespace = session.namespace,
      opts = options(scope.signal)
    const response = await fetch('/prokrust.performance.v1.PerformanceService/Download', {
      method: 'POST',
      headers: {
        ...Object.fromEntries(new Headers(opts.headers)),
        'Content-Type': 'application/json',
      },
      credentials: 'same-origin',
      signal: opts.signal,
      body: JSON.stringify({ namespace, name: c.metadata.name, uid: c.metadata.uid }),
    })
    if (!response.ok) throw new Error((await response.json()).message || 'Capture download failed.')
    const blob = await response.blob()
    if (epoch !== session.epoch || namespace !== session.namespace)
      throw new Error('Workspace context changed.')
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = `${c.metadata.name}.${c.spec.mode === 'Cuda' ? 'nsys-rep' : 'pprof'}`
    link.click()
    URL.revokeObjectURL(url)
  } catch (cause) {
    error.value = errorText(cause)
  }
}
const frames = computed(() => {
  if (!flame.value) return []
  const total = Number(flame.value.total)
  if (!Number.isFinite(total) || total <= 0) return []
  return flame.value.levels.flatMap((level, depth) => {
    let end = 0
    const out: {
      x: number
      width: number
      y: number
      name: string
      share: string
      dim: boolean
    }[] = []
    for (let i = 0; i + 3 < level.values.length; i += 4) {
      const x = end + Number(level.values[i]),
        width = Number(level.values[i + 1]),
        name = flame.value!.names[Number(level.values[i + 3])] || '[unknown]'
      end = x + width
      if (![x, width].every(Number.isFinite) || width < 0 || x < 0 || end > total * 1.001) continue
      out.push({
        x: (x / total) * 1000,
        width: (width / total) * 1000,
        y: depth * 22,
        name,
        share: `${((width / total) * 100).toFixed(1)}%`,
        dim: Boolean(search.value && !name.toLowerCase().includes(search.value.toLowerCase())),
      })
    }
    return out
  })
})
watch(
  () => [props.uid, session.epoch, capabilities.value],
  () => {
    captures.value = []
    targets.value = []
    selected.value = undefined
    flame.value = undefined
    error.value = ''
    if (!modes.value.includes(mode.value)) mode.value = modes.value[0] ?? 'Cpu'
    if (capabilities.value) void refresh()
  },
  { immediate: true },
)
const timer = setInterval(() => {
  if (captures.value.some((c) => !terminal.has(c.status?.phase || 'Pending'))) void refresh()
}, 5000)
onScopeDispose(() => {
  clearInterval(timer)
  scope.abort()
})
</script>
<template>
  <section v-if="modes.length || captures.length" class="panel performance-capture">
    <div class="actions between">
      <h3>Performance</h3>
      <RefreshButton label="Refresh performance" show-label @click="refresh" />
    </div>
    <p v-if="modes.length" class="muted">
      Captures have their own status and do not wake idle compute.
    </p>
    <p
      v-if="modes.includes('Cpu') && (kind === 'BallistaCluster' || kind === 'ConnectorService')"
      class="muted"
    >
      Shared process samples include all concurrent operations in the selected process.
    </p>
    <Message v-if="error" severity="error" :closable="false">{{ error }}</Message>
    <div v-if="modes.length" class="actions">
      <Select v-if="modes.length > 1" v-model="mode" :options="modes" aria-label="Capture mode" />
      <Select
        v-model="duration"
        :options="[15, 30, 60, 120]"
        aria-label="Capture duration in seconds"
      />
      <Select
        v-if="mode === 'Cpu'"
        v-model="selected"
        :options="targets"
        :option-label="(target: Target) => `${target.podName} / ${target.containerName}`"
        placeholder="No running process"
        aria-label="Process to capture"
      />
      <Button
        :label="mode === 'Cuda' ? 'Arm CUDA trace' : 'Capture CPU'"
        :loading="busy"
        :disabled="busy || (mode === 'Cpu' && !selected)"
        @click="start"
      />
    </div>
    <p v-if="modes.includes('Cuda') && mode === 'Cuda'" class="muted">
      Captures the first eight training steps. Requires configured NVIDIA profiling tools and a
      training run that has not started.
    </p>
    <p v-if="!captures.length" class="muted">No performance captures yet.</p>
    <div v-for="capture in captures" :key="capture.metadata.uid" class="capture-row">
      <div>
        <strong>{{ capture.spec.mode }} · {{ capture.spec.durationSeconds }} seconds</strong>
        <StatusGlyph :value="capture.status?.phase || 'Pending'" />
      </div>
      <p v-if="capture.status?.reason">
        {{ capture.status.reason
        }}<span v-if="capture.status.message">: {{ capture.status.message }}</span>
      </p>
      <p v-if="capture.status?.identity" class="muted">
        {{ capture.status.identity.podName }} / {{ capture.status.identity.containerName }}
      </p>
      <div class="actions">
        <Button
          v-if="capture.status?.flamegraph"
          label="View flamegraph"
          text
          @click="view(capture)"
        />
        <Button
          v-if="capture.status?.artifact"
          label="Download capture"
          text
          @click="download(capture)"
        />
        <Button
          v-if="
            modes.includes(capture.spec.mode) && !terminal.has(capture.status?.phase || 'Pending')
          "
          label="Cancel capture"
          severity="secondary"
          text
          @click="cancel(capture)"
        />
      </div>
    </div>
    <div v-if="flame" class="flame-view">
      <label>Find function <input v-model="search" type="search" maxlength="256" /></label>
      <p>{{ focused || 'Point to a frame to inspect its share of sampled CPU time.' }}</p>
      <div class="flame-scroll">
        <svg
          role="img"
          aria-label="CPU flamegraph"
          :viewBox="`0 0 1000 ${Math.max(22, flame.levels.length * 22)}`"
          width="100%"
          :height="Math.max(22, flame.levels.length * 22)"
        >
          <g
            v-for="(frame, index) in frames"
            :key="index"
            :opacity="frame.dim ? 0.25 : 1"
            @mouseenter="focused = `${frame.name} — ${frame.share}`"
          >
            <rect
              :x="frame.x"
              :y="frame.y"
              :width="Math.max(0, frame.width - 0.5)"
              height="21"
              :fill="`hsl(${20 + (index % 6) * 7} 80% 65%)`"
            />
            <text v-if="frame.width > 35" :x="frame.x + 3" :y="frame.y + 15" font-size="11">
              {{ frame.name.slice(0, Math.floor(frame.width / 7)) }}
            </text>
            <title>{{ frame.name }} · {{ frame.share }}</title>
          </g>
        </svg>
      </div>
    </div>
  </section>
</template>
<style scoped>
.capture-row {
  border-top: 1px solid var(--p-content-border-color);
  padding: 0.8rem 0;
}
.flame-scroll {
  overflow: auto;
  max-height: 32rem;
}
.flame-view input {
  margin-left: 0.5rem;
  padding: 0.3rem;
}
.flame-view p {
  overflow-wrap: anywhere;
}
</style>

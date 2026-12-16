<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, watch } from 'vue'
import type {
  LogTarget,
  Resource,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { errorText, options, session, training } from '../api'
import { field, text } from '../resources'
import {
  appendLog,
  isActiveTraining,
  logPrefix,
  tailLimit,
  type TrainingLine,
} from '../training-logs'

const props = defineProps<{ resource: Resource }>()
const active = computed(() => isActiveTraining(props.resource))
const workflow = computed(() => text(field(props.resource.status, 'workflowRef.name')))
const workflowUid = computed(() => text(field(props.resource.status, 'workflowRef.uid')))
const tailNote = ref<HTMLElement>()
const lines = shallowRef<TrainingLine[]>([])
const trimmed = ref(false)
const pending = ref(true)
const running = ref(0)
const discoveryError = ref('')
const failures = ref(new Map<string, string>())
const retry = ref(0)

watch(
  [
    () => session.epoch,
    () => props.resource.namespace,
    () => props.resource.name,
    () => props.resource.uid,
    workflow,
    workflowUid,
    active,
    retry,
  ],
  (_, __, cleanup) => {
    const { namespace, name, uid } = props.resource
    lines.value = []
    trimmed.value = false
    pending.value = true
    running.value = 0
    discoveryError.value = ''
    failures.value = new Map()
    if (!active.value) return

    const controller = new AbortController()
    const streams = new Map<string, AbortController>()
    const completed = new Set<string>()
    const tail: TrainingLine[] = []
    let timer: ReturnType<typeof setTimeout>
    let frame = 0
    function display() {
      if (frame) return
      frame = requestAnimationFrame(() => {
        frame = 0
        // Follow only while the reader can see the end, including inside Activity.
        const end = tailNote.value
        const bounds = end?.getBoundingClientRect()
        const panel = end?.closest('[role="dialog"]')?.getBoundingClientRect()
        const follow =
          bounds &&
          bounds.top >= Math.max(0, panel?.top ?? 0) &&
          bounds.bottom <= Math.min(window.innerHeight, panel?.bottom ?? Infinity) + 1
        lines.value = tail.slice()
        if (follow)
          void nextTick(() => {
            if (!controller.signal.aborted) end?.scrollIntoView({ block: 'nearest' })
          })
      })
    }

    async function read({ podName, container, phase }: LogTarget, follow: boolean) {
      const local = new AbortController()
      streams.set(podName, local)
      const signal = AbortSignal.any([local.signal, controller.signal])
      const prefix = logPrefix(workflow.value, podName)
      let first = true
      try {
        for await (const entry of training.streamTrainingRunLogs(
          { namespace, name, uid, podName, container, tailLines: BigInt(tailLimit), follow },
          options(follow ? signal : AbortSignal.any([signal, AbortSignal.timeout(15000)])),
        )) {
          if (signal.aborted) return
          if (entry.podName !== podName || entry.container !== container)
            throw new Error('Unexpected log source.')
          if (first) failures.value.delete(podName)
          const clipped = appendLog(tail, { pod: podName, prefix, line: entry.line }, first)
          if (clipped) trimmed.value = true
          first = false
          display()
        }
        if (signal.aborted) return
        failures.value.delete(podName)
        if (phase === 'Succeeded' || phase === 'Failed') completed.add(podName)
      } catch (cause) {
        if (!signal.aborted) failures.value.set(podName, errorText(cause))
      } finally {
        if (streams.get(podName) === local) streams.delete(podName)
      }
    }

    async function discover() {
      const signal = controller.signal
      try {
        const result = await training.listTrainingRunLogTargets(
          { namespace, name, uid },
          options(AbortSignal.any([signal, AbortSignal.timeout(15000)])),
        )
        if (signal.aborted) return
        discoveryError.value = ''
        const targets = new Map(
          result.targets
            .filter((t) => t.container === 'main' && t.podName && t.phase !== 'Pending')
            .map((t) => [t.podName, t]),
        )
        running.value = [...targets.values()].filter((t) => t.phase === 'Running').length
        // Leave room for discovery and resource refresh under HTTP/1.1. In a
        // wide fan-out poll all tails in batches instead of starving later pods.
        const follow = running.value <= 4
        for (const [pod, stream] of streams) {
          if (!follow || targets.get(pod)?.phase !== 'Running') {
            stream.abort()
            streams.delete(pod)
          }
        }
        for (const pod of failures.value.keys()) if (!targets.has(pod)) failures.value.delete(pod)
        const snapshots = []
        for (const target of targets.values()) {
          if (completed.has(target.podName) || streams.has(target.podName)) continue
          if (follow && target.phase === 'Running') void read(target, true)
          else snapshots.push(target)
        }
        for (const target of snapshots) {
          if (signal.aborted) return
          await read(target, false)
        }
      } catch (cause) {
        if (!signal.aborted) discoveryError.value = errorText(cause)
      } finally {
        if (!signal.aborted) {
          pending.value = false
          timer = setTimeout(discover, 5000)
        }
      }
    }
    cleanup(() => {
      controller.abort()
      clearTimeout(timer)
      cancelAnimationFrame(frame)
    })
    void discover()
  },
  { immediate: true },
)
</script>
<template>
  <section v-if="active" aria-label="Training logs" class="training-logs">
    <div class="log-header">
      <h3>Live Pod logs</h3>
      <span v-if="running"
        >{{ running > 4 ? 'Refreshing' : 'Following' }} {{ running }}
        {{ running === 1 ? 'pod' : 'pods' }} · main containers</span
      >
    </div>
    <div v-if="discoveryError || failures.size" class="log-errors" role="alert">
      <div v-if="discoveryError">{{ discoveryError }}</div>
      <div v-for="[pod, message] in failures" :key="pod">{{ pod }} · {{ message }}</div>
      <button type="button" @click="retry++">Retry logs</button>
    </div>
    <div class="output" role="log" aria-label="Main container logs" aria-live="off">
      <div v-for="(entry, index) in lines" :key="index">
        <span>{{ entry.prefix }}</span> <span>{{ entry.line }}</span>
      </div>
      <template v-if="!lines.length && !discoveryError && !failures.size">{{
        pending ? 'Looking for training pods…' : 'Waiting for output from main containers…'
      }}</template>
    </div>
    <small ref="tailNote"
      >Latest {{ tailLimit }} lines across all main containers{{
        trimmed ? ' · Earlier output trimmed' : ''
      }}. Logs close when training ends.</small
    >
  </section>
</template>
<style scoped>
.training-logs {
  min-width: 0;
  display: grid;
  gap: 0.6rem;
  color: var(--color-muted);
  font-size: 0.8rem;
}
.log-header {
  display: flex;
  gap: 0.4rem;
  flex-wrap: wrap;
  justify-content: space-between;
  align-items: center;
}
.log-header h3 {
  margin: 0;
  color: var(--color-text);
  font-size: 0.95rem;
}
.output {
  min-width: 0;
  min-height: 8rem;
  padding: 0.9rem;
  border-radius: 6px;
  color: #f4f4f5;
  background: #18181b;
  font:
    0.76rem/1.65 ui-monospace,
    monospace;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.output span:first-child {
  color: #83cce4;
}
.log-errors {
  overflow-wrap: anywhere;
  color: var(--color-danger);
}
.log-errors button {
  cursor: pointer;
  color: inherit;
  font: inherit;
  text-decoration: underline;
  background: none;
  border: none;
  padding: 0;
}
</style>

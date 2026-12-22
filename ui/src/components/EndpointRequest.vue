<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Button from 'primevue/button'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { endpointRequest } from '../endpoint-request'
import { useQueryContext } from '../query-context'

const props = defineProps<{ endpoint: Resource }>()
const context = useQueryContext()
const request = computed(() => endpointRequest(props.endpoint, context?.query.value?.status?.mode))
const message = ref('')
watch(
  () => request.value?.example,
  () => (message.value = ''),
)
async function copy(value: string, label: string) {
  try {
    await navigator.clipboard.writeText(value)
    message.value = label + ' copied.'
  } catch {
    message.value = 'Clipboard unavailable. Select and copy the text manually.'
  }
}
</script>

<template>
  <section v-if="request" class="endpoint-request panel" aria-label="Online inference">
    <div class="request-header">
      <h3>Inference URL</h3>
      <span class="muted">Cluster-local</span>
      <Button
        label="Copy URL"
        size="small"
        severity="secondary"
        outlined
        @click="copy(request.url, 'URL')"
      />
    </div>
    <div class="request-url">
      <strong>POST</strong>
      <code>{{ request.url }}</code>
    </div>
    <p>Use this standard KServe address from a pod allowed to reach the predictor.</p>
    <details>
      <summary>Example request · Python 3</summary>
      <p>
        Replace the entity ID with a key from the graph.
        <template v-if="request.temporal"
          >For temporal models, enter an observation time within the snapshot in Unix
          nanoseconds.</template
        >
        The example reads input types from the model metadata.
      </p>
      <p v-if="request.aliases.length">
        To include an event, define <code>event_row</code> with its key, time, foreign keys and
        enabled features, then uncomment the context line. Use rows from
        <code>{{ request.aliases.join(', ') }}</code>.
      </p>
      <pre><code>{{ request.example }}</code></pre>
      <Button
        label="Copy example"
        size="small"
        severity="secondary"
        outlined
        @click="copy(request.example, 'Example')"
      />
    </details>
    <p v-if="message" role="status">{{ message }}</p>
  </section>
  <p v-else class="muted">The inference URL appears when the current serving revision is ready.</p>
</template>

<style scoped>
.endpoint-request {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 0.75rem;
  font-size: 0.875rem;
}
.request-header,
.request-url {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.75rem;
}
.request-header h3,
.endpoint-request p {
  margin: 0;
}
.request-header button {
  margin-inline-start: auto;
}
.request-url {
  border-radius: 6px;
  padding: 0.8rem 1rem;
  background: var(--color-background);
}
.request-url strong {
  font-size: 0.75rem;
  color: var(--color-primary);
}
.request-url code {
  flex: 1 1 15rem;
  user-select: all;
}
.endpoint-request code {
  overflow-wrap: anywhere;
}
.endpoint-request p {
  color: var(--color-muted);
  line-height: 1.55;
}
.endpoint-request details p {
  margin-top: 0.75rem;
}
.endpoint-request summary {
  font-weight: 550;
  cursor: pointer;
}
.endpoint-request pre {
  max-height: none;
}
</style>

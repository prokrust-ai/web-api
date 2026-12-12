<script setup lang="ts">
import { computed } from 'vue'
import Message from 'primevue/message'
import StatusGlyph from './StatusGlyph.vue'
import { healthSummary } from '../resource-health'
import { field, text } from '../resources'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{ resource: Resource }>()
const health = computed(() => healthSummary(props.resource))
const graphPin = computed(() => typeof props.resource.spec?.expectedGraphDigest === 'string')
const digestMismatch = computed(
  () =>
    (graphPin.value || typeof props.resource.spec?.expectedTableDigest === 'string') &&
    /digest.*(match|chang)|expectedTableDigest|expectedGraphDigest/i.test(
      health.value.primary?.message || '',
    ),
)
</script>
<template>
  <section class="resource-health stack" aria-label="Resource health">
    <div class="health-heading" role="status">
      <StatusGlyph
        :value="health.label"
        :severity="health.severity === 'error' ? 'danger' : health.severity"
      /><span
        >Generation {{ resource.generation.toString() }} · observed
        {{ text(resource.status?.observedGeneration) || 'pending' }}</span
      ><time v-if="health.lastCheck" :datetime="health.lastCheck"
        >Last relevant check: {{ health.lastCheck }}</time
      >
    </div>
    <Message v-if="!health.current && !resource.deletionTimestamp" severity="info" role="status"
      >Generation {{ resource.generation.toString() }} is reconciling. Previous conditions and
      diagnostics are not current.</Message
    >
    <Message
      v-else-if="health.primary"
      :severity="
        health.severity === 'error' ? 'error' : health.severity === 'info' ? 'info' : 'warn'
      "
      role="status"
      ><strong>{{ health.primary.reason }}</strong>
      <p v-if="health.failure?.stage">Stage · {{ health.failure.stage }}</p>
      <p>{{ health.primary.message }}</p>
      <p v-if="health.failure?.retryable">The reported cause is retryable.</p>
      <p v-if="health.failure?.relatedResource">
        Related resource · {{ health.failure.relatedResource }}
      </p>
      <p v-if="health.failure?.suggestedAction">
        <strong>Next step</strong> {{ health.failure.suggestedAction }}
      </p>
      <p v-if="digestMismatch">
        The snapshot remains pinned to its original {{ graphPin ? 'Graph' : 'Table' }} definition.
        Inspect
        {{
          field(resource.spec, graphPin ? 'graphRef.name' : 'tableRef.name') ||
          'the referenced definition'
        }}
        and create a replacement from its current Ready definition, preserving relevant coverage and
        reviewed pins.
      </p>
      <p v-else-if="health.label !== 'Idle' && /ballista/i.test(health.primary.message)">
        Review BallistaCluster/default scheduler, executors and identity diagnostics in Setup.
      </p>
      <p v-else-if="/policy|denied|admission/i.test(health.primary.message)">
        Review the named policy rule and caller permissions. Refresh after the owner updates
        configuration.
      </p>
      <RouterLink
        v-if="digestMismatch && field(resource.spec, graphPin ? 'graphRef.name' : 'tableRef.name')"
        :to="{
          path: '/data',
          query: {
            kind: graphPin ? 'Graph' : 'Table',
            name: text(field(resource.spec, graphPin ? 'graphRef.name' : 'tableRef.name')),
          },
        }"
        >Inspect referenced {{ graphPin ? 'Graph' : 'Table' }} →</RouterLink
      >
      <RouterLink v-else-if="/ballista/i.test(health.primary.message)" to="/setup#ballista"
        >Review Ballista setup →</RouterLink
      >
      <RouterLink
        v-else-if="/artifactstore/i.test(health.primary.message)"
        to="/setup#artifact-store"
        >Review namespace setup · ArtifactStore →</RouterLink
      >
      <RouterLink
        v-else-if="/prokrustpolicy|policy/i.test(health.primary.message)"
        to="/setup#policy"
        >Review namespace setup · ProkrustPolicy →</RouterLink
      >
    </Message>
    <Message v-if="health.severity === 'error' && !health.primary" severity="warn" role="status">
      No current failure details were reported. Check the execution history or available logs.
    </Message>
    <details v-if="health.failureHistory.length">
      <summary>Attempt history ({{ health.failureHistory.length }})</summary>
      <ul>
        <li v-for="(item, index) in health.failureHistory" :key="index">
          <strong>{{ item.code }}</strong>
          <span v-if="item.stage"> · {{ item.stage }}</span>
          <p>{{ item.message }}</p>
          <p v-if="item.suggestedAction">{{ item.suggestedAction }}</p>
        </li>
      </ul>
    </details>
    <details v-if="health.conditions.length">
      <summary>
        {{ health.current ? 'Current' : 'Last observed' }} conditions ({{
          health.conditions.length
        }})
      </summary>
      <dl class="facts">
        <template v-for="c in health.conditions" :key="String(c.type)"
          ><dt>{{ c.type }}</dt>
          <dd>
            {{ c.status }} · {{ c.reason }}
            <p v-if="c.message && String(c.message) !== health.primary?.message">{{ c.message }}</p>
          </dd></template
        >
      </dl>
    </details>
    <Message
      v-for="(diagnostic, i) in health.diagnostics"
      :key="i"
      :severity="diagnostic.severity === 'Error' ? 'error' : 'warn'"
      role="status"
      ><strong>{{ diagnostic.code }}</strong
      >: {{ diagnostic.message }}<span v-if="diagnostic.path"> · {{ diagnostic.path }}</span
      ><span v-if="field(diagnostic, 'sourceSpan.startLine')">
        (line {{ field(diagnostic, 'sourceSpan.startLine') }})</span
      ></Message
    >
  </section>
</template>
<style scoped>
.resource-health {
  gap: 0.6rem;
}
.health-heading {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
  font-size: 12px;
  color: var(--color-muted);
}
.resource-health > details {
  padding: 0 0.75rem;
  border: 1px solid var(--color-border);
  border-radius: 6px;
}
.resource-health > details[open] {
  background: var(--color-background);
}
.resource-health :deep(.p-message p:last-child) {
  margin-bottom: 0;
}
time {
  overflow-wrap: anywhere;
}
dd p {
  margin: 5px 0;
  overflow-wrap: anywhere;
}
</style>

<script setup lang="ts">
import { computed } from 'vue'
import Message from 'primevue/message'
import Checkbox from 'primevue/checkbox'
import { queryResourceLocation, type QueryResourceKind } from '../query-resource-navigation'
import type { ReviewDeletionResponse } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'

const props = defineProps<{
  cascade: NonNullable<ReviewDeletionResponse['queryCascade']>
  resuming: boolean
  disabled: boolean
}>()
const selected = defineModel<boolean>({ required: true })
const titles: Record<string, [string, string]> = {
  TrainingStudy: ['training study', 'training studies'],
  TrainingRun: ['training run', 'training runs'],
  Model: ['model', 'models'],
  PredictionRun: ['prediction run', 'prediction runs'],
}
const groups = computed(() => {
  const grouped = new Map<string, typeof props.cascade.children>()
  for (const child of props.cascade.children) {
    if (!grouped.has(child.kind)) grouped.set(child.kind, [])
    grouped.get(child.kind)!.push(child)
  }
  return Array.from(grouped, ([kind, members]) => ({
    kind,
    title: titles[kind]?.[members.length === 1 ? 0 : 1] || kind,
    members,
  }))
})
function canOpen(kind: string): kind is QueryResourceKind {
  return kind === 'InferenceEndpoint' || Object.hasOwn(titles, kind)
}
</script>

<template>
  <section class="cascade" aria-label="Query deletion review">
    <h3>Dependent resources</h3>
    <p v-if="cascade.children.length">
      Training runs include study trials. Expand a group to review names and UIDs.
    </p>
    <div v-if="groups.length" class="groups">
      <details v-for="group in groups" :key="group.kind">
        <summary>{{ group.members.length }} {{ group.title }}</summary>
        <ul>
          <li v-for="child in group.members" :key="child.uid">
            {{ child.name }} <small class="muted">{{ child.uid }}</small>
          </li>
        </ul>
      </details>
    </div>
    <Message v-if="cascade.blockers.length" severity="warn">
      <strong>{{
        cascade.reason || 'Resolve these dependencies before deleting the query.'
      }}</strong>
      <ul>
        <li v-for="item in cascade.blockers" :key="item.uid">
          <RouterLink
            v-if="canOpen(item.kind) && item.uid"
            :to="queryResourceLocation(item.kind, item)"
          >
            {{ item.kind }}/{{ item.name }}
          </RouterLink>
          <span v-else>{{ item.kind }}/{{ item.name }}</span>
        </li>
      </ul>
    </Message>
    <Message v-else-if="!cascade.allowed && cascade.reason" severity="warn">{{
      cascade.reason
    }}</Message>
    <Message v-else-if="!cascade.permissionsKnown" severity="warn">
      Delete permissions could not be verified.
    </Message>
    <template v-if="cascade.children.length">
      <label class="actions" for="remove-query-children">
        <Checkbox
          v-model="selected"
          binary
          :disabled="disabled || resuming"
          input-id="remove-query-children"
        />
        <span>Also delete all dependent resources ({{ cascade.children.length }})</span>
      </label>
      <Message v-if="resuming" severity="info">
        Resume the original request with the same reviewed resources.
      </Message>
      <Message v-if="cascade.activeCount" severity="warn">
        {{ cascade.activeCount }} {{ cascade.activeCount === 1 ? 'run is' : 'runs are' }}
        active or still cleaning up. Deletion cancels active work and waits for cleanup.
      </Message>
    </template>
  </section>
</template>

<style scoped>
.cascade {
  display: grid;
  gap: 10px;
  min-width: 0;
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}
.cascade h3,
.cascade p,
.cascade ul {
  margin: 0;
}
.cascade h3 {
  font-size: 0.95rem;
}
.groups {
  border: 1px solid var(--color-border);
  border-radius: 8px;
}
.groups details + details {
  border-top: 1px solid var(--color-border);
}
.groups summary {
  cursor: pointer;
  padding: 8px 12px;
  font-weight: 600;
}
.groups ul {
  max-height: 10rem;
  overflow-y: auto;
  padding-bottom: 8px;
}
.groups small {
  display: block;
}
</style>

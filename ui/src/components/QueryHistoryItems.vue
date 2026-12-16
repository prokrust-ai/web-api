<script setup lang="ts">
import { computed, ref } from 'vue'
import InputText from 'primevue/inputtext'
import { useQueryContext } from '../query-context'
import { queryResourceLocation } from '../query-resource-navigation'
import type { queryHistory } from '../query-history'
import { resourceTitle } from '../resource-title'
import { array, phase } from '../resources'
import UiIcon from './UiIcon.vue'

const props = defineProps<{
  items: ReturnType<typeof queryHistory>[0]['items']
}>()
const context = useQueryContext()!
const search = ref('')
const entries = computed(() => {
  const term = search.value.trim().toLocaleLowerCase()
  return props.items
    .map(({ kind, resource }) => ({
      kind,
      resource,
      title: resourceTitle(kind, resource, context.rows.value),
    }))
    .filter(
      ({ resource, title }) =>
        !term ||
        [resource.name, title, phase(resource)].some((value) =>
          value.toLocaleLowerCase().includes(term),
        ),
    )
})
</script>

<template>
  <InputText
    v-if="items.length"
    v-model="search"
    type="search"
    aria-label="Search training history"
    placeholder="Search by title, name or status"
    fluid
  />
  <p v-if="items.length && !entries.length" class="muted" role="status">
    No matching runs or studies.
  </p>
  <RouterLink
    v-for="{ kind, resource, title } in entries"
    :key="resource.uid"
    :to="queryResourceLocation(kind, resource, context)"
    class="history-item"
    :title="resource.name"
  >
    <UiIcon :name="kind === 'TrainingStudy' ? 'graph' : 'activity'" />
    <span class="history-title">{{ title }}</span>
    <small v-if="title !== resource.name" class="history-id">{{ resource.name }}</small>
    <small>
      {{ kind === 'TrainingStudy' ? 'Study' : 'Run' }} · {{ phase(resource) }}
      <template v-if="kind === 'TrainingStudy'">
        · {{ array(resource.status?.trials).length }}
        {{ array(resource.status?.trials).length === 1 ? 'trial' : 'trials' }}</template
      >
    </small>
    <time v-if="resource.creationTimestamp" :datetime="resource.creationTimestamp">{{
      new Date(resource.creationTimestamp).toLocaleString()
    }}</time>
  </RouterLink>
</template>
<style scoped>
.history-item {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 0.2rem 0.52rem;
  align-items: center;
  padding: 0.8rem;
  border-radius: 7px;
  font-size: 0.94rem;
  line-height: 1.3;
  color: var(--color-text);
  text-decoration: none;
}
.history-id {
  overflow-wrap: anywhere;
}
.history-title {
  overflow-wrap: anywhere;
  font-weight: 550;
}
.history-item small,
.history-item time {
  grid-column: 2;
  color: var(--color-muted);
  font-size: 0.74rem;
}
.history-item svg {
  color: var(--color-muted);
}
.history-item:hover {
  background: var(--color-background);
}
@media (min-width: 1160px) {
  .history-item {
    grid-template-columns: auto minmax(0, 1fr) auto;
  }
  .history-item time {
    grid-column: 3;
    grid-row: 1 / span 2;
  }
}
</style>

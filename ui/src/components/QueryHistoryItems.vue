<script setup lang="ts">
import { computed, ref } from 'vue'
import InputText from 'primevue/inputtext'
import { useRoute } from 'vue-router'
import { useQueryContext } from '../query-context'
import { queryResourceLocation } from '../query-resource-navigation'
import { linkedModel, type queryHistory } from '../query-history'
import { resourceTitle } from '../resource-title'
import { array, field, phase } from '../resources'
import UiIcon from './UiIcon.vue'

const props = defineProps<{
  items: ReturnType<typeof queryHistory>[number]['items']
  expanded?: boolean
}>()
const route = useRoute()
const context = useQueryContext()!
const icons = {
  TrainingStudy: 'graph',
  TrainingRun: 'activity',
  Model: 'cube',
  PredictionRun: 'play',
  InferenceEndpoint: 'link',
} as const
const labels = {
  TrainingStudy: 'Study',
  TrainingRun: 'Run',
  Model: 'Model',
  PredictionRun: 'Batch',
  InferenceEndpoint: 'Endpoint',
}
const search = ref('')
const entries = computed(() => {
  const selected = new Set(
    (context.rows.value.TrainingStudy || []).map((study) =>
      field(study.status, 'winner.modelRef.uid'),
    ),
  )
  const names = new Map<string, number>()
  const suffixes = new Map<string, number>()
  const items = props.items.map(({ kind, resource }) => {
    const title = resourceTitle(kind, resource, context.rows.value)
    const model =
      kind === 'PredictionRun' || kind === 'InferenceEndpoint'
        ? linkedModel(resource, context.rows.value)
        : undefined
    const source = model && resourceTitle('Model', model, context.rows.value)
    names.set(title, (names.get(title) || 0) + 1)
    const suffix = resource.name.slice(-6)
    const key = title + '/' + suffix
    suffixes.set(key, (suffixes.get(key) || 0) + 1)
    return {
      suffix,
      key,
      kind,
      resource,
      title,
      source,
      selected: kind === 'Model' && selected.has(resource.uid),
    }
  })
  const term = search.value.trim().toLocaleLowerCase()
  return items
    .filter(
      ({ resource, title }) =>
        !term ||
        [resource.name, title, phase(resource)].some((value) =>
          value.toLocaleLowerCase().includes(term),
        ),
    )
    .map((item) => ({
      ...item,
      duplicate: (names.get(item.title) || 0) > 1,
      suffix: (suffixes.get(item.key) || 0) > 1 ? item.resource.name : item.suffix,
    }))
})
</script>

<template>
  <InputText
    v-if="expanded && items.length"
    v-model="search"
    type="search"
    aria-label="Search training history"
    placeholder="Search by title, name or status"
    fluid
  />
  <p v-if="expanded && items.length && !entries.length" class="muted" role="status">
    No matching runs or studies.
  </p>
  <RouterLink
    v-for="{ kind, resource, title, source, duplicate, selected, suffix } in entries"
    :key="resource.uid"
    :to="queryResourceLocation(kind, resource, context)"
    class="history-item"
    :class="{ expanded }"
    :aria-current="route.query.uid === resource.uid ? 'page' : undefined"
    aria-current-value="false"
    :title="resource.name"
  >
    <UiIcon :name="icons[kind]" />
    <span class="history-title"
      >{{ title
      }}<template v-if="duplicate && !expanded && title !== resource.name">
        · {{ suffix }}</template
      ></span
    >
    <small v-if="expanded && title !== resource.name" class="history-id">{{ resource.name }}</small>
    <small
      >{{ labels[kind] }} · {{ phase(resource) }}<template v-if="selected"> · Selected</template>
      <template v-if="kind === 'TrainingStudy'">
        · {{ array(resource.status?.trials).length }}
        {{ array(resource.status?.trials).length === 1 ? 'trial' : 'trials' }}</template
      >
    </small>
    <small v-if="source" class="history-id">Model · {{ source }}</small>
    <time v-if="expanded && resource.creationTimestamp" :datetime="resource.creationTimestamp">{{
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
  padding: 0.56rem;
  border-radius: 7px;
  font-size: 0.82rem;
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
.history-item[aria-current='page'] {
  background: color-mix(in srgb, var(--color-primary) 11%, transparent);
  color: var(--color-primary);
}
.history-item[aria-current='page'] svg {
  color: currentColor;
}
.history-item.expanded {
  font-size: 0.94rem;
  padding: 0.8rem;
}
@media (min-width: 1160px) {
  .history-item.expanded {
    grid-template-columns: auto minmax(0, 1fr) auto;
  }
  .history-item.expanded time {
    grid-column: 3;
    grid-row: 1 / span 2;
  }
}
</style>

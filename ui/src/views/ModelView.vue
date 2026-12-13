<script setup lang="ts">
import { computed, ref, watch, onScopeDispose } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Button from 'primevue/button'
import Message from 'primevue/message'
import ResourceList from '../components/ResourceList.vue'
import ResourceDetail from '../components/ResourceDetail.vue'
import UiIcon from '../components/UiIcon.vue'
import { resourceApi, options, session, errorText } from '../api'
import { resourceTitle } from '../resource-title'
import { useQueryContext } from '../query-context'
import { ready, field, text } from '../resources'
import { queryParent } from '../query-lineage'
import {
  queryDefinitionLocation,
  queryResourceLocation,
  withComparison,
  queryListLocation,
} from '../query-resource-navigation'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const route = useRoute(),
  router = useRouter(),
  selected = ref<Resource>(),
  error = ref('')
const context = useQueryContext()
const modelName = computed(() => {
  const name = route.params.resourceName || route.query.name
  return typeof name === 'string' ? name : ''
})
const standaloneSource = ref<Resource>()
const source = computed(() => {
  if (!context) return standaloneSource.value
  const { name, uid } = producingRun.value
  return context.rows.value.TrainingRun?.find((run) => run.uid === uid && run.name === name)
})
const sourceChecked = ref(false)
const retained = computed(() => sourceChecked.value && !source.value)
const diagnostics = computed(() => route.query.view === 'diagnostics' && !source.value)
const trainingQuery = computed(() => selected.value && queryParent('Model', selected.value))
const producingRun = computed(() => ({
  name: text(field(selected.value?.spec, 'trainingRunRef.name')),
  uid: text(field(selected.value?.spec, 'trainingRunRef.uid')),
}))
const digests = computed(() => [
  { label: 'Graph snapshot digest', value: text(selected.value?.spec?.graphSnapshotDigest) },
  { label: 'Query digest', value: text(selected.value?.spec?.queryDigest) },
])
let controller = new AbortController()
onScopeDispose(() => controller.abort())
watch(
  [modelName, () => route.query.uid],
  async ([candidate, uid]) => {
    controller.abort()
    const current = (controller = new AbortController())
    error.value = ''
    selected.value = undefined
    standaloneSource.value = undefined
    sourceChecked.value = false
    if (!candidate) return
    try {
      const r = await resourceApi.Model.get(
        { namespace: session.namespace, name: candidate },
        options(current.signal),
      )
      if (current.signal.aborted) return
      if (uid && uid !== r.uid) throw new Error('Model identity changed. Select a current model.')
      if (context) {
        await context.refresh()
        if (current.signal.aborted) return
        if (!context.rows.value.Model?.some((row) => row.uid === r.uid))
          throw new Error('This model is not associated with the selected query.')
      }
      selected.value = r
      session.model = r.name
      if (!route.params.resourceName || !uid) {
        const location = queryResourceLocation('Model', r, context)
        void router.replace({
          ...location,
          query: { ...route.query, name: undefined, ...location.query },
        })
        return
      }
      const { name, uid: runUid } = producingRun.value
      if (name && runUid && !context) {
        try {
          const run = await resourceApi.TrainingRun.get(
            { namespace: r.namespace, name },
            options(current.signal),
          )
          if (current.signal.aborted) return
          if (run.uid === runUid && run.name === name) standaloneSource.value = run
        } catch {
          // A retained model still owns its evaluation and saved training history.
          if (current.signal.aborted) return
        }
      }
      if (source.value && route.query.view === 'diagnostics') {
        // Legacy model diagnostics links belong to the exact run when it survives.
        const target = queryResourceLocation('TrainingRun', source.value, context)
        void router.replace({
          ...target,
          query: { ...route.query, name: undefined, ...target.query },
        })
        return
      }
      sourceChecked.value = true
    } catch (e) {
      if (!current.signal.aborted) error.value = errorText(e)
    }
  },
  { immediate: true },
)
function choose(r: Resource) {
  void router.push(queryResourceLocation('Model', r, context))
}
function close() {
  void router.push(queryListLocation('models', context))
}
function createPredictions() {
  if (!selected.value || !ready(selected.value)) return
  session.model = selected.value.name
  router.push(
    context
      ? context.location('predictions', {
          create: '1',
          model: selected.value.name,
          modelUid: selected.value.uid,
        })
      : queryListLocation('predictions', undefined, {
          create: '1',
          model: selected.value.name,
          modelUid: selected.value.uid,
        }),
  )
}
</script>
<template>
  <template v-if="!modelName">
    <div class="page-heading">
      <div>
        <h2 v-if="context">Models</h2>
        <h1 v-else>Models</h1>
        <p>Review evaluation results and trace each model back to its training run.</p>
      </div>
    </div>
    <ResourceList kind="Model" title="Published models" @select="choose" />
  </template>
  <template v-else>
    <div class="actions between model-toolbar">
      <RouterLink
        :to="queryListLocation('models', context)"
        class="back-link model-link"
        aria-label="Back to models"
      >
        <UiIcon name="back" /> Models
      </RouterLink>
      <Button
        v-if="selected && !diagnostics"
        label="Create predictions"
        icon-pos="right"
        :disabled="!ready(selected)"
        @click="createPredictions"
      >
        <template #icon><UiIcon name="arrow" /></template>
      </Button>
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <div
      v-else-if="selected && (sourceChecked || route.query.view !== 'diagnostics')"
      :class="{ 'model-layout': !diagnostics }"
    >
      <ResourceDetail
        :key="selected.uid"
        kind="Model"
        :resource="selected"
        training-navigation
        :retained-model="retained"
        @updated="selected = $event"
        @close="close"
      />
      <aside
        v-if="!diagnostics"
        class="panel model-provenance"
        aria-labelledby="model-provenance-heading"
      >
        <h2 id="model-provenance-heading"><UiIcon name="link" /> Provenance</h2>
        <dl>
          <div>
            <dt>Task</dt>
            <dd>{{ selected.spec?.task || 'Unavailable' }}</dd>
          </div>
          <div v-if="trainingQuery">
            <dt>Training query</dt>
            <dd>
              <RouterLink :to="queryDefinitionLocation(trainingQuery)" class="model-link">
                {{
                  context?.query.value
                    ? resourceTitle('PredictionQuery', context.query.value)
                    : trainingQuery.name
                }}
                <UiIcon name="arrow" />
              </RouterLink>
            </dd>
          </div>
          <div>
            <dt>Producing run</dt>
            <dd>
              <RouterLink
                v-if="source"
                :to="withComparison(queryResourceLocation('TrainingRun', source, context), route)"
                :title="source.name"
                class="model-link"
              >
                {{ resourceTitle('TrainingRun', source, context?.rows.value) }}
                <UiIcon name="arrow" />
              </RouterLink>
              <span v-else-if="!sourceChecked">Checking run…</span>
              <span v-else
                >{{ producingRun.name || 'Source' }} unavailable. See Training history for saved
                metrics.</span
              >
            </dd>
          </div>
          <div v-for="digest in digests" :key="digest.label">
            <dt>{{ digest.label }}</dt>
            <dd>
              <code v-if="digest.value" class="code">{{ digest.value }}</code><span v-else
                >Unavailable</span
              >
            </dd>
          </div>
        </dl>
      </aside>
    </div>
    <p v-else class="muted" role="status">Opening model…</p>
  </template>
</template>

<style scoped>
.model-toolbar {
  margin-bottom: 1rem;
}
.model-layout {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(220px, 0.36fr);
  align-items: start;
  gap: 1rem;
}
.model-layout > :first-child {
  min-width: 0;
}
.model-link,
.model-provenance h2 {
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
}
.model-link:hover {
  text-decoration: underline;
}
.model-provenance h2 {
  margin-bottom: 0.25rem;
  font-size: 1rem;
}
.model-provenance h2 svg {
  color: var(--color-info);
}
.model-provenance dl {
  margin: 0;
}
.model-provenance dl div {
  padding-block: 0.65rem;
}
.model-provenance dl div + div {
  border-top: 1px solid var(--color-border);
}
.model-provenance dt {
  margin-bottom: 0.2rem;
  color: var(--color-muted);
  font-size: 0.8rem;
}
.model-provenance dd {
  margin: 0;
  overflow-wrap: anywhere;
}
@media (max-width: 1240px) {
  .model-layout {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>

<script setup lang="ts">
import StatusGlyph from '../components/StatusGlyph.vue'
import { protectContextDraft } from '../context-drafts'
import { fieldHelp } from '../field-help'
import FieldHelp from '../components/FieldHelp.vue'

import { ref, computed, watch } from 'vue'
import { onBeforeRouteLeave, useRouter } from 'vue-router'
import Button from 'primevue/button'
import InputText from 'primevue/inputtext'
import Textarea from 'primevue/textarea'
import Message from 'primevue/message'
import ResourcePicker from '../components/ResourcePicker.vue'
import ResourceDetail from '../components/ResourceDetail.vue'
import ReviewCreate from '../components/ReviewCreate.vue'
import UiIcon from '../components/UiIcon.vue'
import { session } from '../api'
import { refreshRecentQueries } from '../recent-queries'
import { useQueryContext } from '../query-context'
import { ready, field, object, array, text } from '../resources'
import { validName } from '../forms'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { queryDefinitionLocation } from '../query-resource-navigation'
const router = useRouter()
const context = useQueryContext()
const selected = ref<Resource>(),
  graph = ref<Resource>(),
  graphName = ref(''),
  name = ref(''),
  pql = ref(''),
  error = ref(''),
  review = ref(false)
const spec = computed(() => ({ graphRef: { name: graphName.value }, pql: pql.value }))
const aliases = computed(() => Object.entries(object(graph.value?.spec?.tables)))
const relationshipCount = computed(() => array(graph.value?.spec?.relations).length)
const dirty = computed(
  () =>
    !selected.value ||
    pql.value !== selected.value.spec?.pql ||
    graphName.value !== field(selected.value.spec, 'graphRef.name'),
)
function edit(r: Resource) {
  selected.value = r
  name.value = r.name
  pql.value = text(r.spec?.pql)
  graphName.value = text(field(r.spec, 'graphRef.name'))
  session.query = r.name
}
watch(
  () => context?.query.value,
  (r) => {
    if (r && !selected.value) edit(r)
    else if (r && r.uid === selected.value?.uid) selected.value = r
  },
  { immediate: true },
)
function save() {
  try {
    validName(name.value)
    if (!ready(graph.value)) throw new Error('Choose a current ready graph.')
    if (!pql.value.trim()) throw new Error('Write a prediction query first.')
    error.value = ''
    review.value = true
  } catch (e) {
    error.value = (e as Error).message
  }
}
function configureTraining() {
  if (!selected.value || !ready(selected.value) || dirty.value) return
  session.query = selected.value.name
  void router.push(
    context
      ? context.location('runs', { create: '1' })
      : {
          path: `/queries/${encodeURIComponent(selected.value.name)}/runs`,
          query: { queryUid: selected.value.uid, create: '1' },
        },
  )
}
const hasDraft = () =>
  review.value || (dirty.value && !!(selected.value || name.value || graphName.value || pql.value))
protectContextDraft(hasDraft)
onBeforeRouteLeave(
  () => !hasDraft() || window.confirm('Leave query? Unsaved changes will be lost.'),
)
function saved(resource: Resource) {
  void refreshRecentQueries()
  edit(resource)
  context?.update(resource)
  if (!context) void router.replace(queryDefinitionLocation(resource))
}
function updated(resource: Resource) {
  selected.value = resource
  context?.update(resource)
}
</script>
<template>
  <template v-if="!context">
    <RouterLink to="/queries" class="definition-back back-link" aria-label="Back to all queries">
      <UiIcon name="back" /> Queries
    </RouterLink>
    <div class="page-heading">
      <div>
        <h1>New query</h1>
        <p>Choose a graph and write the PQL statement that defines what to predict.</p>
      </div>
    </div>
  </template>
  <div class="two-col definition-layout">
    <div class="stack">
      <form
        class="panel stack definition-form"
        aria-labelledby="query-definition-heading"
        @submit.prevent="save"
      >
        <header class="actions between">
          <h2 id="query-definition-heading">Definition</h2>
          <StatusGlyph v-if="selected || hasDraft()" :value="dirty ? 'Unsaved draft' : 'Saved'" />
        </header>
        <div class="form-grid">
          <div class="field">
            <label for="query-name"
              ><span
                >Query name<FieldHelp
                  :label="'Query name'"
                  :text="fieldHelp('Query name')" /></span></label
            ><InputText
              :aria-label="'Query name'"
              id="query-name"
              v-model="name"
              :disabled="!!selected"
              placeholder="revenue-30d"
              required
            />
          </div>
          <ResourcePicker
            id="query-graph"
            v-model="graphName"
            kind="Graph"
            label="Graph definition"
            ready-only
            @selected="graph = $event"
          />
        </div>
        <div class="field">
          <label for="pql"
            ><span
              >Prediction Query Language<FieldHelp
                :label="'Prediction Query Language'"
                :text="fieldHelp('Prediction Query Language')" /></span></label
          ><Textarea
            :aria-label="'Prediction Query Language'"
            id="pql"
            v-model="pql"
            class="pql"
            spellcheck="false"
            autocapitalize="off"
            autocomplete="off"
            placeholder="PREDICT orders.amount FOR EACH orders.order_id"
            required
          />
        </div>
        <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
        <footer class="actions between definition-footer">
          <small v-if="selected" class="muted"
            >Query status reflects the last compiled definition.</small
          >
          <Button label="Review query" type="submit" icon-pos="right" :disabled="!dirty">
            <template #icon><UiIcon name="arrow" /></template>
          </Button>
        </footer>
      </form>
      <ResourceDetail
        v-if="selected"
        :resource="selected"
        kind="PredictionQuery"
        @updated="updated"
        @close="router.push('/queries')"
      />
    </div>
    <aside class="stack" aria-label="Query context and training">
      <section class="panel definition-context" aria-labelledby="query-graph-heading">
        <h2 id="query-graph-heading"><UiIcon name="graph" /> Graph context</h2>
        <p v-if="!graph">Choose a graph to see its table aliases and relationships.</p>
        <template v-else>
          <RouterLink
            class="definition-graph-link"
            :to="{
              path: '/data/graphs/' + encodeURIComponent(graph.name),
              query: { uid: graph.uid },
            }"
          >
            {{ graph.name }} <UiIcon name="arrow" />
          </RouterLink>
          <p>
            {{ aliases.length }} {{ aliases.length === 1 ? 'table' : 'tables' }} ·
            {{ relationshipCount }} {{ relationshipCount === 1 ? 'relationship' : 'relationships' }}
          </p>
          <template v-if="aliases.length">
            <h3>Table aliases</h3>
            <dl class="definition-aliases">
              <div v-for="[alias, entry] in aliases" :key="alias">
                <dt>
                  <code>{{ alias }}</code>
                </dt>
                <dd>{{ field(entry, 'tableRef.name') }}</dd>
              </div>
            </dl>
            <p>Use these aliases to reference tables in PQL.</p>
          </template>
        </template>
      </section>
      <section
        class="panel definition-context definition-training"
        aria-labelledby="query-training-heading"
      >
        <h2 id="query-training-heading"><UiIcon name="activity" /> Training</h2>
        <p>
          {{
            selected && ready(selected) && !dirty
              ? 'Select or prepare compatible snapshot data for this query.'
              : 'Save the query and wait for its current generation to become ready.'
          }}
        </p>
        <Button
          label="Configure training"
          icon-pos="right"
          :disabled="!selected || !ready(selected) || dirty"
          @click="configureTraining"
        >
          <template #icon><UiIcon name="arrow" /></template>
        </Button>
      </section>
    </aside>
  </div>
  <ReviewCreate
    v-model="review"
    kind="PredictionQuery"
    :name="name"
    :spec="spec"
    :existing="selected"
    @saved="saved"
  />
</template>

<style scoped>
.definition-back,
.definition-graph-link {
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
}
.definition-back {
  margin-bottom: 0.85rem;
}
.definition-graph-link {
  font-weight: 650;
  overflow-wrap: anywhere;
}
:is(.definition-back, .definition-graph-link):hover {
  text-decoration: underline;
}
.definition-layout {
  grid-template-columns: minmax(0, 1fr) minmax(250px, 0.38fr);
  align-items: start;
}
.definition-form,
.definition-layout > .stack {
  gap: 1rem;
}
.definition-form h2,
.definition-context h2 {
  margin: 0;
  font-size: 1rem;
}
.definition-context h2 {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  margin-bottom: 0.7rem;
}
.definition-context h2 svg {
  color: var(--color-info);
}
.definition-context p {
  margin: 0.25rem 0 0;
  color: var(--color-muted);
  font-size: 0.875rem;
}
.definition-context h3 {
  margin: 1rem 0 0;
  font-size: 0.8rem;
}
.definition-aliases {
  margin: 0.35rem 0 0.65rem;
}
.definition-aliases div {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 0.35rem 1rem;
  padding: 0.5rem 0;
  border-bottom: 1px solid var(--color-border);
  overflow-wrap: anywhere;
}
.definition-aliases dd {
  margin: 0;
  color: var(--color-muted);
}
.definition-footer {
  padding-top: 0.85rem;
  border-top: 1px solid var(--color-border);
}
.definition-footer :deep(.p-button) {
  margin-inline-start: auto;
}
.definition-training :deep(.p-button) {
  margin-top: 0.8rem;
}
.definition-form :deep(.pql) {
  line-height: 1.6;
  min-height: 12rem;
}
@media (max-width: 1000px) {
  .definition-layout {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>

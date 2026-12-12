<script setup lang="ts">
import { useRouter } from 'vue-router'
import Button from 'primevue/button'
import ResourceList from '../components/ResourceList.vue'
import UiIcon from '../components/UiIcon.vue'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { queryDefinitionLocation } from '../query-resource-navigation'
const router = useRouter()
function open(r: Resource) {
  void router.push(queryDefinitionLocation(r))
}
</script>
<template>
  <div class="page-heading">
    <div>
      <h1>Queries</h1>
      <p>
        Define prediction targets with PQL and inspect the runs, models, and predictions for each
        query.
      </p>
    </div>
    <Button label="New query" @click="router.push('/queries/new')">
      <template #icon><UiIcon name="plus" /></template>
    </Button>
  </div>
  <ResourceList kind="PredictionQuery" title="Saved queries" @select="open" />
</template>

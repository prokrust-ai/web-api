<script setup lang="ts">
import { create } from '@bufbuild/protobuf'
import {
  ActivityReferenceSchema,
  type ActivityReference,
} from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import ActivityPanel from '../components/ActivityPanel.vue'
import { session } from '../api'

const route = useRoute()
const router = useRouter()
const explicitInspection = computed(() => {
  const { inspectKind, inspectName, inspectUid, inspectNamespace } = route.query
  if (
    typeof inspectKind === 'string' &&
    inspectKind &&
    typeof inspectName === 'string' &&
    inspectName &&
    typeof inspectUid === 'string' &&
    inspectUid &&
    inspectNamespace === session.namespace
  ) {
    return create(ActivityReferenceSchema, {
      kind: inspectKind,
      name: inspectName,
      uid: inspectUid,
      namespace: inspectNamespace,
    })
  }
})
const legacyPreparation = computed(() => {
  const { preparation, uid } = route.query
  if (typeof preparation === 'string' && preparation && typeof uid === 'string' && uid) {
    return create(ActivityReferenceSchema, {
      kind: 'SnapshotPreparation',
      name: preparation,
      uid,
      namespace: session.namespace,
    })
  }
})
const inspection = computed(() => explicitInspection.value || legacyPreparation.value)

function selectInspection(reference?: ActivityReference) {
  if (reference) {
    const location = {
      path: route.path,
      hash: route.hash,
      query: {
        ...route.query,
        inspectKind: reference.kind,
        inspectName: reference.name,
        inspectUid: reference.uid,
        inspectNamespace: reference.namespace,
      },
    }
    void router.push(location)
    return
  }
  const { inspectKind, inspectName, inspectUid, inspectNamespace, ...query } = route.query
  if (!explicitInspection.value && legacyPreparation.value) {
    delete query.preparation
    delete query.uid
  }
  const location = { path: route.path, hash: route.hash, query }
  if (router.options.history.state.back === router.resolve(location).fullPath) router.back()
  else void router.push(location)
}
</script>
<template>
  <section class="activity-page">
    <ActivityPanel routed-inspection :inspection="inspection" @update:inspection="selectInspection">
      <template #heading>
        <div class="activity-page-heading">
          <div class="activity-breadcrumb">Workspace / Activity</div>
          <h1>Activity</h1>
          <p>Follow work and the data it depends on.</p>
        </div>
      </template>
    </ActivityPanel>
  </section>
</template>
<style scoped>
.activity-page {
  min-width: 0;
}
.activity-breadcrumb,
.activity-page-heading p {
  color: var(--color-muted);
}
.activity-breadcrumb {
  margin-bottom: 12px;
  font-size: 12px;
}
.activity-page-heading h1 {
  margin: 0;
  color: var(--color-text, #182230);
  font-size: 30px;
  line-height: 1.2;
}
.activity-page-heading p {
  margin: 7px 0 0;
  font-size: 13px;
}
</style>

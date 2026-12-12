<script setup lang="ts">
import { ref, shallowRef, watch, onScopeDispose } from 'vue'
import Message from 'primevue/message'
import Button from 'primevue/button'
import UiIcon from './UiIcon.vue'
import { catalog, options, errorText } from '../api'
import { field, text } from '../resources'
import type { GetTableSnapshotProfileResponse } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{
  namespace: string
  name: string
  uid: string
  expectedManifest?: string
}>()
const profile = shallowRef<GetTableSnapshotProfileResponse>(),
  error = ref(''),
  busy = ref(false)
let controller = new AbortController()
async function load() {
  controller.abort()
  controller = new AbortController()
  const signal = controller.signal
  busy.value = true
  error.value = ''
  profile.value = undefined
  try {
    const result = await catalog.getTableSnapshotProfile(
      { namespace: props.namespace, name: props.name, uid: props.uid },
      options(signal),
    )
    if (signal.aborted) return
    if (
      result.snapshotRef?.namespace !== props.namespace ||
      result.snapshotRef?.name !== props.name ||
      result.snapshotRef?.uid !== props.uid ||
      (props.expectedManifest && result.publishedArtifactDigest !== props.expectedManifest)
    )
      throw new Error('Profile does not match the exact pinned snapshot publication.')
    profile.value = result
  } catch (e) {
    if (!signal.aborted) error.value = errorText(e)
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
watch(
  () => [props.namespace, props.name, props.uid, props.expectedManifest],
  () => void load(),
  { immediate: true },
)
onScopeDispose(() => controller.abort())
</script>
<template>
  <section class="snapshot-profile" :aria-label="name + ' snapshot dates'" :aria-busy="busy">
    <header class="profile-heading">
      <UiIcon name="clock" :size="18" />
      <div>
        <h4>{{ name }} · Snapshot dates</h4>
        <p>
          Observed dates describe event times in this publication. Coverage records the source
          completeness declared when the snapshot was requested.
        </p>
      </div>
    </header>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <p v-if="busy" role="status">Reading verified snapshot statistics…</p>
    <template v-if="profile">
      <Message v-if="profile.unavailableReason" severity="info">{{
        profile.unavailableReason
      }}</Message>
      <div class="profile-groups">
        <section class="profile-fact-group">
          <h5>Observed event dates</h5>
          <dl>
            <div>
              <dt>Earliest (UTC)</dt>
              <dd>
                <time v-if="profile.minimumEventTime" :datetime="profile.minimumEventTime">
                  {{ profile.minimumEventTime }}
                </time>
                <span v-else>Unavailable</span>
              </dd>
            </div>
            <div>
              <dt>Latest (UTC)</dt>
              <dd>
                <time v-if="profile.maximumEventTime" :datetime="profile.maximumEventTime">
                  {{ profile.maximumEventTime }}
                </time>
                <span v-else>Unavailable</span>
              </dd>
            </div>
            <div>
              <dt>Event-time column</dt>
              <dd>
                <code v-if="profile.eventTimeColumn">{{ profile.eventTimeColumn }}</code><span
                  v-else
                  >None designated</span
                >
              </dd>
            </div>
          </dl>
        </section>
        <section class="profile-fact-group declared-coverage">
          <h5>Declared coverage</h5>
          <dl>
            <div>
              <dt>Complete from (UTC)</dt>
              <dd>{{ text(field(profile.declaredCoverage, 'completeFrom')) || 'Not declared' }}</dd>
            </div>
            <div>
              <dt>Complete through (UTC)</dt>
              <dd>
                {{ text(field(profile.declaredCoverage, 'completeThrough')) || 'Not declared' }}
              </dd>
            </div>
          </dl>
        </section>
      </div>
      <dl class="profile-measures">
        <div>
          <dt>Rows in snapshot</dt>
          <dd>
            {{ profile.rowCount === undefined ? 'Unavailable' : profile.rowCount.toString() }}
          </dd>
        </div>
        <div>
          <dt>Null event times</dt>
          <dd>
            {{ profile.nullCount === undefined ? 'Unavailable' : profile.nullCount.toString() }}
          </dd>
        </div>
        <div>
          <dt>Measurement scope</dt>
          <dd>{{ profile.scope }}</dd>
        </div>
      </dl>
    </template>
    <Button v-if="error" label="Retry statistics read" text :disabled="busy" @click="load" />
  </section>
</template>

<style scoped>
.snapshot-profile {
  display: grid;
  min-width: 0;
  gap: 10px;
  padding: 13px;
  border: 1px solid var(--color-border);
  border-radius: 8px;
  background: var(--color-surface);
  overflow-wrap: anywhere;
}
.profile-heading {
  display: flex;
  gap: 8px;
}
.profile-heading .ui-icon {
  margin-top: 1px;
  color: var(--color-info);
}
.profile-heading h4,
.profile-fact-group h5 {
  margin: 0 0 4px;
  font-size: 14px;
}
.snapshot-profile p,
dt {
  margin: 0;
  color: var(--color-muted);
  font-size: 12px;
  line-height: 1.5;
}
.profile-groups,
.profile-measures {
  display: grid;
  gap: 8px;
}
.profile-groups {
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 225px), 1fr));
}
.profile-measures {
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 118px), 1fr));
  margin: 0;
}
.profile-fact-group,
.profile-measures > div {
  padding: 9px 11px;
  border-radius: 6px;
  background: var(--color-background);
}
.profile-fact-group.declared-coverage {
  background: var(--color-info-soft);
}
.declared-coverage h5 {
  color: var(--color-info);
}
.profile-fact-group dl {
  display: grid;
  gap: 6px;
  margin: 0;
}
dd {
  margin: 0;
  font-size: 13px;
  font-variant-numeric: tabular-nums;
}
.snapshot-profile > .p-button {
  justify-self: start;
}
</style>

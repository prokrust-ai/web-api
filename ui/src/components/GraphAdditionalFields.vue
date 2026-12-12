<script setup lang="ts">
import { computed } from 'vue'
import type { JsonObject } from '@bufbuild/protobuf'
import { fieldChanges, displayValue } from '../object-draft'
const props = defineProps<{ before?: JsonObject; after: JsonObject }>()
const changes = computed(() => fieldChanges(props.before || {}, props.after))
</script>
<template>
  <section v-if="changes.length" class="additional-fields" aria-label="Additional fields">
    <h5>Additional fields</h5>
    <dl>
      <div v-for="change in changes" :key="change.path" class="additional-change">
        <dt>{{ change.path }}</dt>
        <dd v-if="before">
          <span class="value-label">Before:</span> {{ displayValue(change.before) }}
        </dd>
        <dd>
          <span class="value-label">{{ before ? 'After:' : 'Value:' }}</span>
          {{ displayValue(change.after) }}
        </dd>
      </div>
    </dl>
  </section>
</template>
<style scoped>
.additional-fields {
  min-width: 0;
  display: grid;
  gap: 8px;
  border-top: 1px solid var(--p-content-border-color);
  padding-top: 8px;
}
h5,
dl,
dd {
  margin: 0;
}
dl {
  min-width: 0;
  display: grid;
  gap: 10px;
}
.additional-change {
  min-width: 0;
  display: grid;
  gap: 4px;
  overflow-wrap: anywhere;
  font-size: 13px;
}
dt {
  font-weight: 600;
}
.value-label {
  color: var(--p-text-muted-color);
}
</style>

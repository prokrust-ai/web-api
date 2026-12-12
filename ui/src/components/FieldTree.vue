<script setup lang="ts">
import { computed, ref } from 'vue'
import Button from 'primevue/button'
import { fieldLabel } from '../config-schemas'
defineOptions({ name: 'FieldTree' })
const props = withDefaults(defineProps<{ value: unknown; label?: string; depth?: number }>(), {
  depth: 0,
})
const entries = computed(() =>
  Array.isArray(props.value)
    ? props.value.map((value, index) => [String(index + 1), value] as const)
    : props.value && typeof props.value === 'object'
      ? Object.entries(props.value).sort(([a], [b]) => a.localeCompare(b))
      : [],
)
const limit = ref(50),
  opened = ref<Record<string, boolean>>({})
const visibleEntries = computed(() => entries.value.slice(0, limit.value))
function expanded(key: string) {
  return opened.value[key] ?? props.depth === 0
}
function toggle(key: string, event: Event) {
  opened.value[key] = (event.target as HTMLDetailsElement).open
}
const grouped = computed(() => props.value !== null && typeof props.value === 'object')
function scalar(value: unknown) {
  return value === null
    ? 'None'
    : value === undefined
      ? 'Not available'
      : value === true
        ? 'Yes'
        : value === false
          ? 'No'
          : String(value)
}
</script>
<template>
  <section class="field-tree" :aria-label="label">
    <p v-if="!grouped">{{ scalar(value) }}</p>
    <p v-else-if="!entries.length" class="muted">
      {{ Array.isArray(value) ? 'No entries.' : 'No fields.' }}
    </p>
    <dl v-else>
      <div v-for="[key, item] in visibleEntries" :key="key" class="tree-entry">
        <template v-if="item !== null && typeof item === 'object'">
          <details :open="expanded(key)" @toggle="toggle(key, $event)">
            <summary>{{ Array.isArray(value) ? 'Entry ' + key : fieldLabel(key) }}</summary>
            <FieldTree v-if="expanded(key)" :value="item" :depth="depth + 1" />
          </details>
        </template>
        <template v-else
          ><dt>{{ Array.isArray(value) ? 'Entry ' + key : fieldLabel(key) }}</dt>
          <dd>{{ scalar(item) }}</dd></template
        >
      </div>
    </dl>
    <Button
      v-if="entries.length > limit"
      :label="'Show more fields (' + limit + ' of ' + entries.length + ')'"
      text
      size="small"
      @click="limit += 50"
    />
  </section>
</template>
<style scoped>
.field-tree,
dl,
.tree-entry {
  min-width: 0;
}
dl {
  margin: 0;
  display: grid;
  gap: 10px;
}
.tree-entry {
  padding: 8px 0;
  border-bottom: 1px solid var(--p-content-border-color);
}
dt,
summary {
  font-weight: 600;
  font-size: 13px;
}
dd {
  margin: 5px 0 0;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}
summary {
  cursor: pointer;
}
details > .field-tree {
  margin: 10px 0 0 12px;
}
p {
  margin: 0;
  overflow-wrap: anywhere;
}
</style>

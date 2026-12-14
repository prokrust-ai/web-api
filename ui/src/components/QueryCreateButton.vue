<script setup lang="ts">
import Button from 'primevue/button'
import UiIcon from './UiIcon.vue'
import { useRoute } from 'vue-router'
import { useQueryContext } from '../query-context'

// The active view owns readiness, draft state and any pinned model identity.
const context = useQueryContext()
const route = useRoute()
defineProps<{ label: 'New training' | 'New prediction'; disabled?: boolean }>()
defineEmits<{ click: [] }>()
</script>

<template>
  <Teleport
    :to="
      context?.compact.value && !route.params.resourceName ? '#query-list-create' : '#query-create'
    "
    :disabled="!context"
  >
    <Button
      type="button"
      :label="label"
      :size="context ? 'small' : undefined"
      :disabled="disabled"
      @click="$emit('click')"
    >
      <template v-if="!context?.compact.value" #icon><UiIcon name="plus" /></template>
    </Button>
  </Teleport>
</template>

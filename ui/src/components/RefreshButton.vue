<script setup lang="ts">
import Button from 'primevue/button'

defineProps<{ label: string; showLabel?: boolean }>()
</script>

<template>
  <Button
    v-if="showLabel"
    class="refresh-button"
    :label="label"
    text
    severity="secondary"
    size="small"
  >
    <template v-if="$attrs.loading" #default>{{ label }}…</template>
  </Button>
  <Button v-else class="refresh-button" :aria-label="label" :title="label">
    <template #icon>
      <svg
        aria-hidden="true"
        width="16"
        height="16"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
      >
        <path d="M20 11a8 8 0 1 0-2.34 5.66L21 13m0 6v-6h-6" />
      </svg>
    </template>
  </Button>
</template>

<style scoped>
.refresh-button :deep(svg) {
  flex-shrink: 0;
}

@media (pointer: coarse) {
  .refresh-button {
    min-width: 44px;
    min-height: 44px;
  }
}
</style>

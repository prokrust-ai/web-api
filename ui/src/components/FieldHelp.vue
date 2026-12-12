<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'
defineProps<{ label: string; text: string }>()
const id = useId()
const hovered = ref(false),
  focused = ref(false),
  opened = ref(false)
const button = ref<HTMLSpanElement>()
const tooltip = ref<HTMLSpanElement>()
const position = ref({ left: '8px', top: '8px' })
const visible = computed(() => opened.value || hovered.value || focused.value)
watch(visible, async (shown) => {
  if (!shown) {
    tooltip.value?.hidePopover()
    return
  }
  await nextTick()
  if (!visible.value || !button.value || !tooltip.value) return
  tooltip.value.showPopover()
  const anchor = button.value.getBoundingClientRect()
  const bounds = tooltip.value.getBoundingClientRect()
  const left = Math.max(8, Math.min(anchor.left, window.innerWidth - bounds.width - 8))
  const below = anchor.bottom + 6
  const top =
    anchor.top >= bounds.height + 14
      ? anchor.top - bounds.height - 6
      : Math.min(below, window.innerHeight - bounds.height - 8)
  position.value = { left: left + 'px', top: top + 'px' }
})
function close() {
  focused.value = false
  opened.value = false
  hovered.value = false
}
</script>
<template>
  <span class="field-help" @mouseenter="hovered = true" @mouseleave="hovered = false">
    <!-- A native button inside a field label would receive clicks forwarded by that label. -->
    <span
      ref="button"
      role="button"
      tabindex="0"
      class="field-help-button"
      :aria-label="'Help: ' + label"
      :aria-describedby="id"
      :aria-expanded="opened || hovered || focused"
      @focus="focused = true"
      @blur="close"
      @click.stop.prevent="opened = !opened"
      @keydown.enter.stop.prevent="opened = !opened"
      @keydown.space.stop.prevent
      @keyup.space.stop.prevent="opened = !opened"
      @keydown.esc.stop="close"
    >
      ?
    </span>
    <Teleport to="body">
      <span
        popover="manual"
        ref="tooltip"
        :id="id"
        role="tooltip"
        class="field-help-text"
        :style="position"
        >{{ text }}</span
      >
    </Teleport>
  </span>
</template>
<style scoped>
.field-help {
  display: inline-block;
  position: relative;
  margin-inline-start: 0.35rem;
}
.field-help-button {
  display: inline-grid;
  place-items: center;
  box-sizing: border-box;
  line-height: 1;
  border: 1px solid currentColor;
  border-radius: 50%;
  background: transparent;
  color: inherit;
  width: 1.25rem;
  height: 1.25rem;
  font: inherit;
  font-size: 0.8rem;
  cursor: help;
  padding: 0;
}
.field-help-text {
  position: fixed;
  inset: auto;
  margin: 0;
  width: min(20rem, calc(100vw - 16px));
  max-height: calc(100vh - 16px);
  overflow: auto;
  padding: 0.65rem;
  border: 1px solid var(--color-border);
  border-radius: 0.35rem;
  background: var(--color-surface);
  color: var(--color-text);
  box-shadow: 0 4px 15px #0003;
  font-weight: normal;
}
</style>

<script setup lang="ts">
import { ref, watch } from 'vue'
import UiIcon from './UiIcon.vue'
import { statusIcon } from '../status-icon'

const props = defineProps<{ value: string; severity?: string; inOption?: boolean }>()
const trigger = ref<HTMLElement>()
const tooltip = ref<HTMLElement>()
const shown = ref(false)

function activate(event: MouseEvent) {
  // A connection option handles selection itself.
  if (props.inOption) return
  event.stopPropagation()
  event.preventDefault()
  shown.value = true
}
function pointer(event: PointerEvent) {
  if (event.pointerType !== 'touch') shown.value = event.type === 'pointerenter'
}
function close() {
  shown.value = false
}
function dismissOutside(event: Event) {
  if (!trigger.value?.contains(event.target as Node)) close()
}
function escape(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.stopPropagation()
    close()
  }
}
watch(
  shown,
  (open, _, onCleanup) => {
    const tip = tooltip.value
    if (!open || !tip || !trigger.value) return
    tip.showPopover()
    const anchor = trigger.value.getBoundingClientRect()
    const { width, height } = tip.getBoundingClientRect()
    const beside = window.innerWidth >= 768 && anchor.left >= width + 14
    const x = beside ? anchor.left - width - 6 : anchor.left + (anchor.width - width) / 2
    const y = beside
      ? anchor.top + (anchor.height - height) / 2
      : anchor.top >= height + 14
        ? anchor.top - height - 6
        : anchor.bottom + 6
    tip.style.left = Math.max(8, Math.min(x, window.innerWidth - width - 8)) + 'px'
    tip.style.top = Math.max(8, Math.min(y, window.innerHeight - height - 8)) + 'px'
    window.addEventListener('resize', close)
    window.addEventListener('scroll', close, true)
    document.addEventListener('pointerdown', dismissOutside, true)
    document.addEventListener('keydown', escape, true)
    onCleanup(() => {
      tip.hidePopover()
      window.removeEventListener('resize', close)
      window.removeEventListener('scroll', close, true)
      document.removeEventListener('pointerdown', dismissOutside, true)
      document.removeEventListener('keydown', escape, true)
    })
  },
  { flush: 'post' },
)
</script>

<template>
  <component
    :is="inOption ? 'span' : 'button'"
    ref="trigger"
    :type="inOption ? undefined : 'button'"
    class="status-glyph"
    @pointerenter="pointer"
    @pointerleave="pointer"
    @focus="shown = true"
    @blur="close"
    @click="activate"
  >
    <UiIcon :name="statusIcon(value, severity)" :size="19" />
    <span class="status-label">{{ value }}</span>
    <Teleport to="body">
      <span v-if="shown" ref="tooltip" popover="manual" role="tooltip" class="status-tip">{{
        value
      }}</span>
    </Teleport>
  </component>
</template>

<style scoped>
.status-glyph {
  position: relative;
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 28px;
  height: 28px;
  vertical-align: middle;
  padding: 0;
  border: 0;
  background: transparent;
  border-radius: 5px;
  color: #63636a;
  cursor: help;
}
:global(.dark .status-glyph) {
  color: #bcbcc2;
}
.status-glyph:focus-visible {
  outline: 2px solid currentColor;
  outline-offset: 1px;
}
.status-label {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.status-tip {
  position: fixed;
  inset: auto;
  margin: 0;
  padding: 6px 10px;
  border: 0;
  border-radius: 6px;
  background: var(--color-text);
  color: var(--color-surface);
  font-size: 12px;
  line-height: 1.4;
  font-weight: 500;
  max-width: min(280px, 100vw - 36px);
  overflow-wrap: anywhere;
  pointer-events: none;
}
</style>

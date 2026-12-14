<script lang="ts">
import type { InjectionKey, Ref } from 'vue'

export const sectionMenuKey: InjectionKey<{
  mobile: Ref<boolean>
  target: Ref<HTMLElement | undefined>
}> = Symbol('section-menu')
</script>

<script setup lang="ts">
import { inject } from 'vue'
defineProps<{ title: string }>()
const menu = inject(sectionMenuKey, undefined)
</script>

<template>
  <slot v-if="!menu?.mobile.value" />
  <Teleport v-else-if="menu.target.value" :to="menu.target.value">
    <div class="menu-section">
      <strong>{{ title }}</strong>
      <slot />
    </div>
  </Teleport>
</template>

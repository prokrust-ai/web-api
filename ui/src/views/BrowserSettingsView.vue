<script setup lang="ts">
import { setThemePreference, themePreference } from '../theme'
</script>

<template>
  <section class="settings-page">
    <header class="settings-heading"><h1>Browser</h1></header>
    <label class="theme-picker">
      Appearance
      <select
        :value="themePreference"
        @change="setThemePreference(($event.target as HTMLSelectElement).value)"
      >
        <option value="system">System</option>
        <option value="light">Light</option>
        <option value="dark">Dark</option>
      </select>
    </label>
  </section>
</template>

<style scoped>
.theme-picker {
  display: grid;
  justify-self: start;
  gap: 6px;
}
.theme-picker select {
  font: inherit;
  color: var(--color-text);
  background: var(--color-subtle);
  border: 1px solid var(--color-border);
  border-radius: 6px;
  padding: 7px 26px 7px 9px;
  cursor: pointer;
}
</style>

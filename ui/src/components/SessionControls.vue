<script setup lang="ts">
import Button from 'primevue/button'
import { session } from '../api'
defineEmits<{ signOut: [] }>()
</script>

<template>
  <div class="session">
    <template v-if="session.identity">
      <details class="session-identity">
        <summary :title="session.identity.email || 'Email unavailable'">
          {{ session.identity.email || 'Email unavailable' }}
        </summary>
        <div class="panel identity-panel">
          <strong>Groups ({{ session.identity.groups.length }})</strong>
          <ul v-if="session.identity.groups.length" aria-label="Groups" tabindex="0">
            <li v-for="group in session.identity.groups" :key="group">{{ group }}</li>
          </ul>
          <p v-else class="muted">No groups supplied by the sign-in provider.</p>
        </div>
      </details>
    </template>
    <template v-else-if="session.token">
      <small v-if="!session.cookieSession" class="muted">Sign-in resets on reload</small>
      <span class="namespace" :title="session.namespace">{{ session.namespace }}</span><span
        class="muted"
        >Kubernetes session</span
      >
    </template>
    <Button
      v-if="session.identity || session.token"
      :label="session.identity ? 'Sign out' : 'Disconnect'"
      severity="secondary"
      text
      size="small"
      @click="$emit('signOut')"
    />
  </div>
</template>

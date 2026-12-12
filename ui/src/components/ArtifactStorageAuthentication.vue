<script setup lang="ts">
import { computed } from 'vue'
import Select from 'primevue/select'
import InputText from 'primevue/inputtext'
import type { JsonObject } from '@bufbuild/protobuf'
import { object, field, text } from '../resources'
import { secretAuth, keyLayouts } from '../artifact-storage'

const config = defineModel<JsonObject>({ required: true })
const props = defineProps<{ backend: 'S3' | 'GCS'; disabled?: boolean; readOnly?: boolean }>()
const s3Options = [
  { label: 'Kubernetes Secret', value: 'Secret' },
  { label: 'Workload identity', value: 'WorkloadIdentity' },
]
const gcsOptions = [
  { label: 'Application Default Credentials', value: 'ADC' },
  { label: 'Workload identity federation', value: 'Federation' },
]
const options = computed(() => (props.backend === 'S3' ? s3Options : gcsOptions))
const mode = computed(() =>
  props.backend === 'S3'
    ? text(field(config.value, 'auth.type'))
    : field(config.value, 'auth.federation')
      ? 'Federation'
      : 'ADC',
)
function selectMode(next: string) {
  if (mode.value === next) return
  const result = { ...config.value }
  if (props.backend === 'S3') {
    delete result.serviceAccountName
    result.auth =
      next === 'WorkloadIdentity'
        ? { type: next, workloadIdentity: { provider: 'IRSA', roleArn: '' } }
        : secretAuth()
  } else {
    result.auth =
      next === 'Federation'
        ? { federation: { audience: '', configKey: '', configMapRef: { name: '' } } }
        : {}
  }
  config.value = result
}
const keyOptions = Object.entries(keyLayouts).map(([value, keys]) => ({
  value,
  label: keys.accessKeyIdKey + ' / ' + keys.secretAccessKeyKey,
}))
const keyLayout = computed(() =>
  field(config.value, 'auth.secretRef.accessKeyIdKey') === keyLayouts.camel.accessKeyIdKey
    ? 'camel'
    : 'aws',
)
const includeToken = computed(() => !!field(config.value, 'auth.secretRef.sessionTokenKey'))
function setSecretKeys(layout: keyof typeof keyLayouts, token: boolean) {
  config.value = {
    ...config.value,
    auth: secretAuth(text(field(config.value, 'auth.secretRef.name')), layout, token),
  }
}
const fields = computed(() => {
  const entries: { label: string; path: string; options?: string[]; optional?: boolean }[] = []
  if (mode.value === 'Secret') {
    entries.push({ label: 'Secret name', path: 'auth.secretRef.name' })
    if (props.readOnly) {
      for (const [label, key] of [
        ['Access key ID key', 'accessKeyIdKey'],
        ['Secret access key key', 'secretAccessKeyKey'],
        ['Session token key', 'sessionTokenKey'],
      ]) {
        if (field(config.value, 'auth.secretRef.' + key))
          entries.push({ label, path: 'auth.secretRef.' + key })
      }
    }
  } else if (mode.value === 'WorkloadIdentity') {
    entries.push(
      {
        label: 'Provider',
        path: 'auth.workloadIdentity.provider',
        options: ['IRSA', 'EKSPodIdentity'],
      },
      { label: 'IAM role ARN', path: 'auth.workloadIdentity.roleArn' },
    )
  } else if (mode.value === 'Federation') {
    entries.push(
      { label: 'Audience', path: 'auth.federation.audience' },
      { label: 'ConfigMap name', path: 'auth.federation.configMapRef.name' },
      { label: 'ConfigMap key', path: 'auth.federation.configKey' },
    )
  }
  if (
    props.backend === 'GCS' ||
    mode.value === 'WorkloadIdentity' ||
    config.value.serviceAccountName
  ) {
    entries.push({
      label: 'Service account name',
      path: 'serviceAccountName',
      optional: mode.value !== 'WorkloadIdentity',
    })
  }
  return entries
})
function update(path: string, value: string | undefined) {
  const keys = path.split('.')
  const result = { ...config.value }
  let current = result
  for (const key of keys.slice(0, -1)) {
    const child = { ...object(current[key]) }
    current[key] = child
    current = child
  }
  const key = keys[keys.length - 1]
  if (path === 'serviceAccountName' && !value) delete current[key]
  else current[key] = value ?? ''
  config.value = result
}
</script>
<template>
  <div class="structured-fields storage-auth-fields">
    <label class="field"
      ><span>Authentication</span>
      <span v-if="readOnly">{{ options.find((item) => item.value === mode)?.label || mode }}</span>
      <Select
        v-else
        aria-label="Authentication"
        :model-value="mode"
        :options="options"
        option-label="label"
        option-value="value"
        :disabled="disabled"
        @update:model-value="selectMode"
      />
    </label>
    <label v-for="item in fields" :key="item.path" class="field">
      <span>{{ item.label }}{{ item.optional ? ' (optional)' : '' }}</span>
      <span v-if="readOnly">{{ text(field(config, item.path)) || '—' }}</span>
      <Select
        v-else-if="item.options"
        :aria-label="item.label"
        :model-value="field(config, item.path)"
        :options="item.options"
        :disabled="disabled"
        @update:model-value="update(item.path, $event)"
      />
      <InputText
        v-else
        :aria-label="item.label"
        :model-value="text(field(config, item.path))"
        :aria-required="!item.optional"
        :disabled="disabled"
        @update:model-value="update(item.path, $event)"
      />
    </label>
    <details v-if="mode === 'Secret' && !readOnly">
      <summary>Secret key mapping</summary>
      <label class="field"
        ><span>Access key names</span>
        <Select
          aria-label="Access key names"
          :options="keyOptions"
          option-value="value"
          option-label="label"
          :model-value="keyLayout"
          :disabled="disabled"
          @update:model-value="setSecretKeys($event, includeToken)"
        />
      </label>
      <label
        ><input
          type="checkbox"
          :checked="includeToken"
          :disabled="disabled"
          @change="setSecretKeys(keyLayout, ($event.target as HTMLInputElement).checked)"
        />
        Use session token key <code>{{ keyLayouts[keyLayout].sessionTokenKey }}</code></label
      >
    </details>
  </div>
</template>
<style scoped>
.storage-auth-fields {
  display: grid;
  gap: 1rem;
  min-width: 0;
}
</style>

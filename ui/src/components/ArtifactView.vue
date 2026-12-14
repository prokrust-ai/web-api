<script setup lang="ts">
import { computed, nextTick, ref, onScopeDispose, useId, watch } from 'vue'
import Button from 'primevue/button'
import Select from 'primevue/select'
import Message from 'primevue/message'
import { catalog, prediction, options, errorText } from '../api'
import PreviewGrid from './PreviewGrid.vue'
import RefreshButton from './RefreshButton.vue'
import UiIcon from './UiIcon.vue'
import { identity } from '../resources'
import { collectDownload } from '../download'
import type {
  ArtifactFile,
  Resource,
  PreviewArtifactResponse,
} from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
const props = defineProps<{ resource: Resource; kind: 'TableSnapshot' | 'PredictionRun' }>()
const pickerId = useId()
const predictionPreview = computed(() => props.kind === 'PredictionRun')
const rowLimit = computed(() => (predictionPreview.value ? 10 : 50))
const previewPanel = ref<HTMLElement>()
const files = ref<ArtifactFile[]>([]),
  fileIndex = ref<number>(),
  manifest = ref(''),
  nextFiles = ref(0),
  moreFiles = ref(false)
const preview = ref<PreviewArtifactResponse>(),
  offset = ref(0n),
  history = ref<bigint[]>([]),
  busy = ref(false),
  error = ref('')
const selectedFile = computed(() => files.value.find((file) => file.index === fileIndex.value))
let controller = new AbortController()
function clearPreview() {
  preview.value = undefined
  offset.value = 0n
  history.value = []
}
function api() {
  return props.kind === 'TableSnapshot'
    ? {
        list: catalog.listTableSnapshotFiles,
        preview: catalog.previewTableSnapshot,
        download: catalog.downloadTableSnapshotFile,
      }
    : {
        list: prediction.listPredictionRunFiles,
        preview: prediction.previewPredictionRun,
        download: prediction.downloadPredictionRunFile,
      }
}
async function list(more = false) {
  busy.value = true
  error.value = ''
  const signal = controller.signal
  try {
    const r = await api().list(
      { ...identity(props.resource), offset: more ? nextFiles.value : 0 },
      options(signal),
    )
    if (signal.aborted) return
    if (more && r.manifestDigest !== manifest.value)
      throw new Error('Publication changed. Refresh the file list.')
    files.value = more ? [...files.value, ...r.files] : r.files
    manifest.value = r.manifestDigest
    nextFiles.value = r.nextOffset
    moreFiles.value = r.hasMore
    if (!more) {
      fileIndex.value = files.value[0]?.index
      clearPreview()
    }
  } catch (e) {
    if (!signal.aborted) error.value = errorText(e)
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
async function show(page: 'first' | 'next' | 'previous' = 'first') {
  if (fileIndex.value === undefined) return
  const requested =
    page === 'next'
      ? preview.value!.nextRowOffset
      : page === 'previous'
        ? history.value.at(-1)!
        : 0n
  busy.value = true
  error.value = ''
  const signal = controller.signal
  try {
    const result = await api().preview(
      {
        ...identity(props.resource),
        manifestDigest: manifest.value,
        fileIndex: fileIndex.value,
        rowOffset: requested,
        rowLimit: rowLimit.value,
      },
      options(signal),
    )
    if (signal.aborted) return
    if (page === 'next') history.value.push(offset.value)
    else if (page === 'previous') history.value.pop()
    else history.value = []
    offset.value = requested
    preview.value = result
    if (predictionPreview.value && page !== 'first') {
      await nextTick()
      const panel = previewPanel.value
      if (panel && panel.getBoundingClientRect().top < 0) {
        panel.scrollIntoView({ block: 'start' })
      }
    }
  } catch (e) {
    if (!signal.aborted) {
      preview.value = undefined
      error.value = errorText(e)
    }
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
async function download() {
  const file = selectedFile.value
  if (!file) return
  busy.value = true
  error.value = ''
  const signal = controller.signal
  try {
    const chunks = api().download(
      { ...identity(props.resource), manifestDigest: manifest.value, fileIndex: file.index },
      options(signal),
    )
    const bytes = await collectDownload(chunks, file, manifest.value)
    if (signal.aborted) return
    const url = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }))
    const a = document.createElement('a')
    a.href = url
    a.download = file.filename.split('/').pop() || 'artifact.parquet'
    a.click()
    setTimeout(() => URL.revokeObjectURL(url), 1000)
  } catch (e) {
    if (!signal.aborted) error.value = errorText(e)
  } finally {
    if (!signal.aborted) busy.value = false
  }
}
watch(
  () => props.resource.uid,
  () => {
    controller.abort()
    controller = new AbortController()
    files.value = []
    clearPreview()
    fileIndex.value = undefined
    void list()
  },
  { immediate: true },
)
onScopeDispose(() => controller.abort())
</script>
<template>
  <section class="panel stack artifact-panel" aria-label="Published files">
    <header class="actions between artifact-header">
      <h3>Published files</h3>
      <RefreshButton label="Refresh files" show-label :disabled="busy" @click="list()" />
      <p>
        Preview up to {{ rowLimit }} rows at a time. Browser previews and downloads support files up
        to 16 MiB.
      </p>
    </header>
    <div v-if="files.length" class="artifact-file">
      <div class="field artifact-picker">
        <label :for="pickerId">Published file</label>
        <Select
          :input-id="pickerId"
          v-model="fileIndex"
          :options="files"
          option-label="filename"
          option-value="index"
          placeholder="Select a published file"
          aria-label="Published file"
          :disabled="busy"
          @change="clearPreview"
        />
      </div>
      <div class="actions">
        <Button label="Preview rows" :disabled="!selectedFile || busy" @click="show()" />
        <Button
          label="Download file"
          severity="secondary"
          outlined
          :disabled="!selectedFile || busy"
          @click="download"
        >
          <template #icon><UiIcon name="download" /></template>
        </Button>
      </div>
      <div class="actions artifact-file-meta">
        <small v-if="selectedFile" class="muted"
          >{{ selectedFile.sizeBytes.toLocaleString() }} bytes</small
        >
        <Button
          v-if="moreFiles"
          label="More files"
          text
          size="small"
          :disabled="busy"
          @click="list(true)"
        />
      </div>
    </div>
    <Message v-if="error" severity="error" role="alert">{{ error }}</Message>
    <p v-if="busy" role="status" class="artifact-status muted">
      Verifying and reading published content…
    </p>
    <p v-if="!busy && !error && !files.length" class="artifact-status muted">No published files.</p>
    <div
      v-if="preview"
      ref="previewPanel"
      class="artifact-preview"
      :class="{ 'prediction-preview': predictionPreview }"
    >
      <PreviewGrid :columns="preview.columns" :rows="preview.rows" :row-offset="offset" />
      <footer class="actions between">
        <small class="muted" role="status">
          <template v-if="preview.rows.length">
            Rows {{ (offset + 1n).toLocaleString() }}–{{
              (offset + BigInt(preview.rows.length)).toLocaleString()
            }}
            of {{ preview.totalRows.toLocaleString() }}
          </template>
          <template v-else>No rows at this offset.</template>
        </small>
        <div class="actions">
          <Button
            label="Previous rows"
            severity="secondary"
            text
            size="small"
            :disabled="!history.length || busy"
            @click="show('previous')"
          />
          <Button
            label="Next rows"
            outlined
            size="small"
            :disabled="!preview.hasMore || busy"
            @click="show('next')"
          />
        </div>
      </footer>
    </div>
  </section>
</template>

<style scoped>
.artifact-panel {
  gap: 0.85rem;
}
.artifact-header {
  row-gap: 0.25rem;
}
.artifact-header h3 {
  margin: 0;
}
.artifact-header p {
  flex-basis: 100%;
}
.artifact-header p,
.artifact-status {
  margin: 0;
  color: var(--color-muted);
  font-size: 0.85rem;
}
.artifact-file {
  display: flex;
  flex-wrap: wrap;
  align-items: end;
  gap: 0.5rem 0.75rem;
  padding: 0.85rem;
  border: 1px solid var(--color-border);
  border-radius: 7px;
  background: var(--color-background);
}
.artifact-picker {
  flex: 1 1 16rem;
  min-width: 0;
}
.artifact-picker :deep(.p-select-label) {
  overflow: hidden;
  text-overflow: ellipsis;
}
.artifact-file-meta {
  flex-basis: 100%;
  min-height: 1.25rem;
}
.artifact-preview {
  overflow: clip;
  scroll-margin-block-start: 1rem;
  border: 1px solid var(--color-border);
  border-radius: 7px;
}
.prediction-preview :deep(.preview-grid) {
  max-height: none;
  overflow-x: auto;
}
.artifact-preview :deep(.preview-grid) {
  border: 0;
  border-radius: 0;
}
.artifact-preview :deep(.preview-grid:focus-visible) {
  outline-offset: -2px;
}
.artifact-preview footer {
  gap: 0.35rem 0.8rem;
  padding: 0.5rem 0.8rem;
}
</style>

import type { JsonObject } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { resourceApi, options, session } from './api'
import { field, object, text, ready } from './resources'
import { validName } from './forms'
import { publishedSnapshotPin } from './snapshot-selection'
export type GraphSourceKind = 'GraphSnapshot' | 'SnapshotPreparation'
export type ModelSourceKind = 'Model' | 'TrainingRun' | 'TrainingStudy'
export type SourceKind = GraphSourceKind | ModelSourceKind
/** Submission names intent. A pending producer needs no invented output identity. */
export function sourceIntent(kind: SourceKind, name: string, resource?: Resource): JsonObject {
  validName(name)
  if (resource && resource.name !== name) throw new Error('Refresh the selected source identity.')
  const expected: JsonObject = resource?.uid ? { producerUid: resource.uid } : {}
  if (resource && ready(resource) && kind === 'GraphSnapshot') {
    const pin = publishedSnapshotPin(resource)
    expected.output = {
      uid: pin.uid!,
      artifactDigest: pin.artifactDigest!,
      dataIdentity: pin.dataIdentity!,
    }
  }
  if (resource && ready(resource) && kind === 'Model') {
    const artifactDigest = field(resource.spec, 'artifact.digest')
    if (typeof artifactDigest === 'string' && /^sha256:[0-9a-f]{64}$/.test(artifactDigest))
      expected.output = { uid: resource.uid, artifactDigest }
  }
  return { kind, name, ...(Object.keys(expected).length ? { expected } : {}) }
}
/** Recheck only an explicitly selected identity; readiness is resolved by the controller. */
export async function validateSourceIntent(source: JsonObject, signal?: AbortSignal) {
  const expected = object(source.expected)
  if (!expected.producerUid) return
  const kind = text(source.kind) as SourceKind
  if (
    !['GraphSnapshot', 'SnapshotPreparation', 'Model', 'TrainingRun', 'TrainingStudy'].includes(
      kind,
    )
  )
    throw new Error('Unsupported input source kind.')
  const current = await resourceApi[kind].get(
    { namespace: session.namespace, name: text(source.name) },
    options(signal),
  )
  if (current.uid !== expected.producerUid)
    throw new Error('Reviewed source identity changed. Select the intended current producer.')
  const output = object(expected.output)
  if (Object.keys(output).length) {
    const actual = object(sourceIntent(kind, current.name, current).expected)
    const actualOutput = object(actual.output)
    if (Object.entries(output).some(([key, value]) => actualOutput[key] !== value))
      throw new Error(
        'Reviewed snapshot publication changed. Review the selected data again before creating work.',
      )
  }
}
export async function validateInputSources(spec: JsonObject, signal?: AbortSignal) {
  const input = object(spec.template || spec)
  for (const key of ['graphSnapshotSource', 'modelSource']) {
    const source = object(field(input, key))
    if (source.name) await validateSourceIntent(source, signal)
  }
}

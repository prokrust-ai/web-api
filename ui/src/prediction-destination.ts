import type { JsonObject } from '@bufbuild/protobuf'
import type { ConnectorProvider } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/providers_pb'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { installedKinds } from './connectors'
import { array, field, text } from './resources'
import { sameSource } from './source-connection'

export type DestinationReference = { apiVersion: string; kind: string; name: string }

export function destinationTypes(providers: ConnectorProvider[], backend: string) {
  const kinds: Record<string, string> = {
    S3: 'S3Connection',
    GCS: 'GCSConnection',
    BigQuery: 'BigQueryConnection',
  }
  const kind = kinds[backend]
  return installedKinds(providers).filter(
    (entry) => entry.provider.enabled && entry.form.type?.kind === kind,
  )
}

export function destinationReady(resource?: Resource) {
  return (
    !!resource &&
    !resource.deletionTimestamp &&
    resource.generation > 0n &&
    text(resource.status?.observedGeneration) === String(resource.generation) &&
    /^sha256:[a-f0-9]{64}$/.test(text(resource.status?.configDigest)) &&
    ['RuntimeReady', 'AcceptingNewScans'].every((type) => {
      const matching = array(resource.status?.conditions).filter(
        (condition) => field(condition, 'type') === type,
      )
      return (
        matching.length === 1 &&
        field(matching[0], 'status') === 'True' &&
        text(field(matching[0], 'observedGeneration')) === String(resource.generation)
      )
    })
  )
}

export function destinationReference(
  reference: DestinationReference | undefined,
  selected: Resource | undefined,
): JsonObject {
  if (
    !reference?.apiVersion ||
    !reference.kind ||
    !reference.name ||
    !selected ||
    reference.name !== selected.name ||
    !destinationReady(selected)
  )
    throw new Error('Select a Ready destination connection from an installed provider.')
  return { apiVersion: reference.apiVersion, kind: reference.kind, name: reference.name }
}

export function verifyDestinationConnection(selected: Resource, current: Resource) {
  if (
    !sameSource(selected, current) ||
    selected.status?.configDigest !== current.status?.configDigest ||
    !destinationReady(current)
  )
    throw new Error('Destination connection changed or is not Ready. Select it and review again.')
}

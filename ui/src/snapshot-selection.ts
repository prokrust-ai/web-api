import type { JsonObject } from '@bufbuild/protobuf'
import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { field, ready } from './resources'
export function snapshotUnavailableReason(query: Resource | undefined, snapshot: Resource) {
  if (!query) return 'Select a query to check compatibility'
  if (field(snapshot.spec, 'data.graphRef.name') !== field(query.spec, 'graphRef.name'))
    return 'Different graph from the selected query'
  if (!ready(snapshot)) return `Not ready: ${snapshot.status?.phase || 'reconciling'}`
  if (
    query.status?.graphDigest &&
    field(snapshot.spec, 'data.expectedGraphDigest') !== query.status.graphDigest
  )
    return 'Graph data definition differs from the selected query'
  return undefined
}
/** Only a current Ready snapshot of the validated query's graph may be selected. */
export function compatibleSnapshot(query: Resource | undefined, snapshot: Resource) {
  return snapshotUnavailableReason(query, snapshot) === undefined
}

/** Capture the exact durable publication selected by the user. */
export function publishedSnapshotPin(snapshot: Resource): JsonObject {
  const artifactDigest = field(snapshot.status, 'publication.artifactDigest')
  const dataIdentity = field(snapshot.status, 'dataIdentity')
  if (
    !ready(snapshot) ||
    !snapshot.name ||
    !snapshot.uid ||
    typeof artifactDigest !== 'string' ||
    !/^sha256:[0-9a-f]{64}$/.test(artifactDigest) ||
    typeof dataIdentity !== 'string' ||
    !/^sha256:[0-9a-f]{64}$/.test(dataIdentity)
  )
    throw new Error(
      'Selected snapshot has no current verified publication. Refresh or select a published snapshot.',
    )
  return { name: snapshot.name, uid: snapshot.uid, artifactDigest, dataIdentity }
}
export function assertPublishedSnapshotPin(snapshot: Resource, expected: JsonObject) {
  const current = publishedSnapshotPin(snapshot)
  if (
    ['name', 'uid', 'artifactDigest', 'dataIdentity'].some((key) => current[key] !== expected[key])
  )
    throw new Error(
      'Reviewed snapshot publication changed. Review the selected data again before creating work.',
    )
}

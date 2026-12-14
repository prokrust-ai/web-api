import { Code, ConnectError } from '@connectrpc/connect'
import type { JsonObject } from '@bufbuild/protobuf'
import { catalog, resourceApi, options, type Kind } from './api'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { cloneObject, sameObject } from './object-draft'
export class DefinitionConflict extends Error {
  constructor(
    message: string,
    public readonly latest?: Resource,
  ) {
    super(message)
    this.name = 'DefinitionConflict'
  }
}
type UpdateArgs = {
  baseline: Resource
  spec: JsonObject
  get: typeof catalog.getTable
  update: typeof catalog.updateTable
  signal?: AbortSignal
}
export function managed(resource: Resource) {
  return !!(
    resource.annotations['argocd.argoproj.io/tracking-id'] ||
    resource.annotations['meta.helm.sh/release-name'] ||
    resource.labels['argocd.argoproj.io/instance'] ||
    resource.labels['app.kubernetes.io/managed-by'] === 'Helm'
  )
}
// The reviewed baseline spec, not a status resourceVersion, is the edit precondition.
// Each write still uses the latest exact Kubernetes resourceVersion atomically.
export async function updateWithBaseline({
  baseline,
  spec,
  get,
  update,
  signal,
}: UpdateArgs): Promise<Resource> {
  const expected = cloneObject(baseline.spec),
    desired = cloneObject(spec),
    identity = { uid: baseline.uid, namespace: baseline.namespace, name: baseline.name }
  for (let attempt = 0; attempt < 3; attempt++) {
    signal?.throwIfAborted()
    const latest = await get(
      { namespace: identity.namespace, name: identity.name },
      options(signal),
    )
    if (
      latest.uid !== identity.uid ||
      latest.namespace !== identity.namespace ||
      latest.name !== identity.name
    )
      throw new DefinitionConflict(
        'This resource was replaced. Your draft is retained; select the new resource before editing.',
        latest,
      )
    if (managed(latest))
      throw new DefinitionConflict(
        'This definition is managed by GitOps or Helm. Update its owning configuration; your draft is retained.',
        latest,
      )
    if (!sameObject(latest.spec, expected))
      throw new DefinitionConflict(
        'The saved definition changed. Your draft is retained; compare the changed fields before saving.',
        latest,
      )
    try {
      return await update(
        {
          namespace: identity.namespace,
          name: identity.name,
          uid: identity.uid,
          resourceVersion: latest.resourceVersion,
          spec: desired,
        },
        options(signal),
      )
    } catch (error) {
      if (!(error instanceof ConnectError) || error.code !== Code.Aborted) throw error
      if (attempt === 2)
        throw new DefinitionConflict(
          'The resource is updating too quickly to save safely. Your draft is retained; try saving again.',
        )
    }
  }
  throw new Error('Unreachable definition update state')
}
export async function updateDefinition(
  kind: Kind,
  baseline: Resource,
  spec: JsonObject,
  signal?: AbortSignal,
): Promise<Resource> {
  const api = resourceApi[kind]
  if (!api.update) throw new Error('This resource does not support editing.')
  return updateWithBaseline({ baseline, spec, get: api.get, update: api.update, signal })
}

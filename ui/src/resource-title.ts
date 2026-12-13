import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { Kind } from './api'
import { array, field, text } from './resources'

export const titleAnnotation = 'prokrust.ai/title'

export function explicitTitle(resource: Resource): string {
  return resource.annotations?.[titleAnnotation]?.trim() ?? ''
}

type ResourceLists = Partial<Record<Kind, Resource[]>>

// Trial suffixes contain seed *indices*. Resolve the pinned run to read its actual seed.
export function resourceTitle(kind: Kind, resource: Resource, rows?: ResourceLists): string {
  const title = explicitTitle(resource)
  if (title) return title
  if (kind !== 'Model' && kind !== 'TrainingRun') return resource.name
  const name = kind === 'Model' ? text(field(resource.spec, 'trainingRunRef.name')) : resource.name
  const uid = kind === 'Model' ? text(field(resource.spec, 'trainingRunRef.uid')) : resource.uid
  if (name && uid) {
    for (const study of rows?.TrainingStudy ?? []) {
      if (study.namespace !== resource.namespace) continue
      const trial = array(study.status?.trials).find(
        (item) =>
          field(item, 'trainingRun.uid') === uid && field(item, 'trainingRun.name') === name,
      )
      if (!trial) continue
      if (
        kind === 'Model' &&
        field(trial, 'modelRef') &&
        (field(trial, 'modelRef.uid') !== resource.uid ||
          field(trial, 'modelRef.name') !== resource.name)
      )
        continue
      const index = field(trial, 'candidateIndex')
      const seed = text(field(trial, 'seed'))
      if (typeof index === 'number' && Number.isSafeInteger(index) && index >= 0 && seed) {
        return `${explicitTitle(study) || study.name} · Candidate ${index + 1} · Seed ${seed}`
      }
    }
  }
  return name || resource.name
}

export function resourceLabel(kind: Kind, resource: Resource, rows?: ResourceLists): string {
  const title = resourceTitle(kind, resource, rows)
  return title === resource.name ? title : `${title} (${resource.name})`
}

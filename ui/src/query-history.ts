import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { Kind } from './api'
import type { QueryResourceKind } from './query-resource-navigation'
import { array, field } from './resources'
import { isActiveTraining } from './training-logs'

type Item = { kind: QueryResourceKind; resource: Resource }
type Rows = Partial<Record<Kind, Resource[]>>
const newestFirst = (a: Item, b: Item) =>
  (Date.parse(b.resource.creationTimestamp) || 0) -
    (Date.parse(a.resource.creationTimestamp) || 0) ||
  a.resource.name.localeCompare(b.resource.name)

// Only hide runs which are reachable from a comparison. An orphaned trial or
// a study whose controller has not yet recorded this trial stays accessible.
export function trialStudy(run: Resource, studies: Resource[]) {
  const owner =
    run.annotations['ml.prokrust.ai/training-study-uid'] ||
    run.labels['ml.prokrust.ai/training-study-uid']
  return studies.find(
    (study) =>
      (!owner || study.uid === owner) &&
      study.namespace === run.namespace &&
      array(study.status?.trials).some(
        (trial) =>
          field(trial, 'trainingRun.uid') === run.uid &&
          field(trial, 'trainingRun.name') === run.name,
      ),
  )
}

export function queryHistory(rows: Rows) {
  const items = (...kinds: QueryResourceKind[]) =>
    kinds
      .flatMap((kind) => (rows[kind] || []).map((resource) => ({ kind, resource })))
      .sort(newestFirst)
  const runs = items('TrainingStudy', 'TrainingRun').filter(
    (item) => item.kind === 'TrainingStudy' || !trialStudy(item.resource, rows.TrainingStudy || []),
  )
  return [
    { tab: 'runs', label: 'Training', items: runs },
    { tab: 'models', label: 'Models', items: items('Model') },
    {
      tab: 'predictions',
      label: 'Predictions',
      items: items('PredictionRun', 'InferenceEndpoint'),
    },
  ] as const
}

export function queryLanding(groups: ReturnType<typeof queryHistory>) {
  const active = groups[0].items.find(({ resource }) => isActiveTraining(resource))
  return (
    active ||
    groups
      .flatMap((group) => group.items)
      .filter((item) => !item.resource.deletionTimestamp)
      .sort(newestFirst)[0]
  )
}

// A scoring query may use a model owned by a different training query.
// Follow exact bindings only. Never substitute a replacement with the same name.
export function predictionModelRef(resource: Resource) {
  const binding = field(resource.status, 'sourceBindings.model')
  const source = resource.spec?.modelSource
  const pins = [
    field(binding, 'output'),
    field(resource.status, 'resolved.modelRef'),
    field(source, 'expected.output'),
    field(binding, 'producer.kind') === 'Model' ? field(binding, 'producer') : undefined,
    field(source, 'kind') === 'Model'
      ? {
          name: field(source, 'name'),
          uid: field(source, 'expected.producerUid'),
        }
      : undefined,
  ]
  let name = '',
    uid = ''
  for (const pin of pins) {
    const nextName = field(pin, 'name')
    const nextUid = field(pin, 'uid')
    if (nextName) {
      if (typeof nextName !== 'string' || (name && nextName !== name)) return
      name = nextName
    }
    if (nextUid) {
      if (typeof nextUid !== 'string' || (uid && nextUid !== uid)) return
      uid = nextUid
    }
  }
  if (name && uid) return { name, uid }
}

export function linkedModel(resource: Resource, rows?: Rows) {
  const pin = predictionModelRef(resource)
  if (!pin) return
  return rows?.Model?.find(
    (model) =>
      model.namespace === resource.namespace && model.name === pin.name && model.uid === pin.uid,
  )
}

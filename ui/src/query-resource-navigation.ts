import type { Resource } from '@buf/prokrust_control-api.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { QueryContext } from './query-context'

export function queryDefinitionLocation({ name, uid }: Pick<Resource, 'name' | 'uid'>) {
  return { path: `/queries/${encodeURIComponent(name)}/definition`, query: { queryUid: uid } }
}

export type QueryResourceKind =
  'TrainingRun' | 'TrainingStudy' | 'Model' | 'PredictionRun' | 'InferenceEndpoint'

const destinations = {
  TrainingRun: ['runs/run', '/train/run'],
  TrainingStudy: ['runs/study', '/train/study'],
  Model: ['models', '/model'],
  PredictionRun: ['predictions/run', '/predict/run'],
  InferenceEndpoint: ['predictions/endpoint', '/predict/endpoint'],
} as const

export function queryResourceLocation(
  kind: QueryResourceKind,
  resource: Pick<Resource, 'name' | 'uid'>,
  context?: QueryContext,
) {
  const [scoped, standalone] = destinations[kind]
  const name = encodeURIComponent(resource.name)
  return context
    ? context.location(`${scoped}/${name}`, { uid: resource.uid })
    : { path: `${standalone}/${name}`, query: { uid: resource.uid } }
}

export function queryListLocation(
  tab: 'runs' | 'models' | 'predictions',
  context?: QueryContext,
  query: Record<string, string> = {},
) {
  return context
    ? context.location(tab, query)
    : { path: { runs: '/train', models: '/model', predictions: '/predict' }[tab], query }
}

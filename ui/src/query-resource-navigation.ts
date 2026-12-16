import type { RouteLocationNormalizedLoaded } from 'vue-router'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { QueryContext } from './query-context'

export function queryWorkspaceLocation({ name, uid }: Pick<Resource, 'name' | 'uid'>) {
  // "new" is a valid Kubernetes name and a reserved top-level route.
  return {
    path: '/queries/' + encodeURIComponent(name) + (name === 'new' ? '/open' : ''),
    query: { queryUid: uid },
  }
}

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

export function studyTrialLocation(
  trial: Pick<Resource, 'name' | 'uid'>,
  route: Pick<RouteLocationNormalizedLoaded, 'query' | 'params'>,
  context?: QueryContext,
) {
  return fromStudy(queryResourceLocation('TrainingRun', trial, context), route)
}

export function studyModelLocation(
  model: Pick<Resource, 'name' | 'uid'>,
  route: Pick<RouteLocationNormalizedLoaded, 'query' | 'params'>,
  context?: QueryContext,
) {
  return fromStudy(queryResourceLocation('Model', model, context), route)
}

function fromStudy(
  destination: ReturnType<typeof queryResourceLocation>,
  route: Pick<RouteLocationNormalizedLoaded, 'query' | 'params'>,
) {
  const { metric, axis, uid } = route.query
  const study = route.params.resourceName
  if (typeof study !== 'string' || typeof uid !== 'string') return destination
  return {
    ...destination,
    query: {
      ...destination.query,
      study,
      studyUid: uid,
      ...(typeof metric === 'string' ? { studyMetric: metric } : {}),
      ...(typeof axis === 'string' ? { studyAxis: axis } : {}),
    },
  }
}

// Preserve a trial's comparison settings through its model and back to the run.
export function withComparison(
  location: ReturnType<typeof queryResourceLocation>,
  route: Pick<RouteLocationNormalizedLoaded, 'query' | 'params'>,
) {
  const { study, studyUid, studyMetric, studyAxis } = route.query
  if (typeof study !== 'string' || typeof studyUid !== 'string') return location
  return {
    ...location,
    query: {
      ...location.query,
      study,
      studyUid,
      ...(typeof studyMetric === 'string' ? { studyMetric } : {}),
      ...(typeof studyAxis === 'string' ? { studyAxis } : {}),
    },
  }
}

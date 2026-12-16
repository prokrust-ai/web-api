import { inject, type InjectionKey, type Ref } from 'vue'
import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { Kind } from './api'

export const queryKinds: Kind[] = [
  'PredictionQuery',
  'TrainingStudy',
  'TrainingRun',
  'Model',
  'PredictionRun',
  'InferenceEndpoint',
]
export type QueryContext = {
  query: Ref<Resource | undefined>
  rows: Ref<Partial<Record<Kind, Resource[]>>>
  loading: Ref<boolean>
  compact: Ref<boolean>
  errors: Ref<Partial<Record<Kind, string>>>
  refresh: () => Promise<void>
  update: (resource: Resource) => void
  updateResource: (kind: Kind, resource: Resource) => void
  location: (
    tab: string,
    params?: Record<string, string>,
  ) => { path: string; query: Record<string, string> }
}
export const queryContextKey: InjectionKey<QueryContext> = Symbol('query-context')
export const useQueryContext = () => inject(queryContextKey, undefined)

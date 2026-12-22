import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import { maxConstraints, newConstraint } from './study-constraints'
import { field, text } from './resources'
import { neutralExpertProfile, signalKeys, type ExpertProfile } from './training-options'
export const workspaceDraftPrefix = 'prokrust.workspaceDraft.v2.'
const fields = [
  'name',
  'query',
  'snapshot',
  'snapshotKind',
  'objective',
  'constraints',
  'checkpoint',
  'validationInterval',
  'minDelta',
  'reportRanking',
  'forecastLength',
  'lagTimesteps',
  'yearOverYear',
  'seeds',
  'hiddenDimensions',
  'concurrent',
  'hidden',
  'fanout',
  'strategy',
  'dropout',
  'learningRate',
  'batchSize',
  'epochs',
  'patience',
  'workers',
  'train',
  'validation',
  'test',
  'start',
  'end',
  'step',
  'anchorMode',
  'eventTable',
  'entityRelation',
  'independentTemporal',
  'independentFamily',
  'historicalLinks',
  'excludeSeen',
  'negativeSampling',
  'pairHistory',
  'useExperts',
  'compareHistory',
  'expertProfiles',
  'pairwise',
  'hardPoolSize',
  'resources',
] as const
export type SelectionPin = {
  name: string
  uid: string
  semanticDigest: string
  graphDigest: string
}
export type TrainingDraft = {
  form: Record<string, unknown>
  mode: 'TrainingStudy' | 'TrainingRun'
  queryPin?: SelectionPin
  snapshotPin?: SelectionPin
}
export type DraftStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>
const key = (namespace: string, scope: string) =>
  workspaceDraftPrefix + 'train.' + namespace + (scope ? '.' + scope : '')
function storage(): DraftStorage {
  return globalThis.sessionStorage
}
function record(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {}
}
function pin(value: unknown): SelectionPin | undefined {
  const obj = record(value)
  if (
    typeof obj.name !== 'string' ||
    typeof obj.uid !== 'string' ||
    !obj.name ||
    !obj.uid ||
    obj.name.length > 253 ||
    obj.uid.length > 253
  )
    return
  return {
    name: obj.name,
    uid: obj.uid,
    semanticDigest: typeof obj.semanticDigest === 'string' ? obj.semanticDigest : '',
    graphDigest: typeof obj.graphDigest === 'string' ? obj.graphDigest : '',
  }
}
function budget(value: unknown) {
  const result: Record<string, Record<string, string>> = {}
  for (const section of ['requests', 'limits']) {
    const values = record(record(value)[section])
    const entries = Object.entries(values).filter(
      ([name, quantity]) =>
        !['__proto__', 'constructor', 'prototype'].includes(name) &&
        typeof quantity === 'string' &&
        quantity.length <= 128,
    )
    if (entries.length) result[section] = Object.fromEntries(entries) as Record<string, string>
  }
  return result
}
function selectForm(value: unknown) {
  const obj = record(value),
    form: Record<string, unknown> = {}
  for (const name of fields) {
    const v = obj[name]
    if (name === 'resources') {
      if (v && typeof v === 'object') form[name] = budget(v)
    } else if (name === 'independentFamily') {
      if (v === 'IndependentTemporalV1' || v === 'IndependentTemporalV2') form[name] = v
    } else if (name === 'negativeSampling') {
      if (
        typeof v === 'string' &&
        ['Uniform', 'MixedHard', 'UniformEligible', 'Stratified'].includes(v)
      )
        form[name] = v
    } else if (name === 'constraints') {
      if (Array.isArray(v) && v.length <= maxConstraints)
        form[name] = v.map((item) => {
          const src = record(item)
          const row = newConstraint()
          row.relative = src.relative === true
          for (const key of ['metric', 'min', 'max', 'minRatio'] as const) {
            const raw = src[key]
            if (typeof raw === 'string' && raw.length <= 128) row[key] = raw
          }
          return row
        })
    } else if (name === 'expertProfiles') {
      if (Array.isArray(v) && v.length && v.length <= 16) {
        form[name] = v.map((value) => {
          const src = record(value)
          const profile = neutralExpertProfile()
          for (const k of [...Object.keys(profile), ...signalKeys] as (keyof ExpertProfile)[]) {
            const n = src[k]
            if (typeof n === 'number' && Number.isFinite(n)) profile[k] = n
          }
          return profile
        })
      }
    } else if (
      [
        'reportRanking',
        'independentTemporal',
        'historicalLinks',
        'excludeSeen',
        'pairHistory',
        'pairwise',
        'useExperts',
        'compareHistory',
      ].includes(name)
    ) {
      if (typeof v === 'boolean') form[name] = v
    } else if (
      (typeof v === 'string' && v.length <= 16384) ||
      (typeof v === 'number' && Number.isFinite(v))
    )
      form[name] = v
  }
  return form
}
export function readTrainingDraft(
  namespace: string,
  store?: DraftStorage,
  scope = '',
): TrainingDraft | undefined {
  try {
    const raw = (store || storage()).getItem(key(namespace, scope))
    if (!raw || raw.length > 65536) return
    const data = record(JSON.parse(raw))
    if (
      data.version !== 2 ||
      data.namespace !== namespace ||
      !['TrainingStudy', 'TrainingRun'].includes(String(data.mode))
    )
      return
    const form = selectForm(data.form)
    // Before the family selector, an enabled independent draft always meant V1.
    if (form.independentTemporal && !form.independentFamily)
      form.independentFamily = 'IndependentTemporalV1'
    return {
      form,
      mode: data.mode as TrainingDraft['mode'],
      queryPin: pin(data.queryPin),
      snapshotPin: pin(data.snapshotPin),
    }
  } catch {
    return
  }
}
export function writeTrainingDraft(
  namespace: string,
  draft: TrainingDraft,
  store?: DraftStorage,
  scope = '',
): boolean {
  try {
    const raw = JSON.stringify({
      version: 2,
      namespace,
      mode: draft.mode,
      form: selectForm(draft.form),
      queryPin: pin(draft.queryPin),
      snapshotPin: pin(draft.snapshotPin),
    })
    if (raw.length > 65536) return false
    ;(store || storage()).setItem(key(namespace, scope), raw)
    return true
  } catch {
    return false
  }
}
export function selectionPin(resource: Resource, kind: 'query' | 'snapshot'): SelectionPin {
  return {
    name: resource.name,
    uid: resource.uid,
    semanticDigest: kind === 'query' ? text(resource.status?.semanticDigest) : '',
    graphDigest:
      kind === 'query'
        ? text(resource.status?.graphDigest)
        : text(field(resource.spec, 'data.expectedGraphDigest')),
  }
}
export function matchesSelectionPin(
  resource: Resource,
  expected: SelectionPin | undefined,
  kind: 'query' | 'snapshot',
) {
  if (!expected) return false
  const actual = selectionPin(resource, kind)
  return (
    actual.name === expected.name &&
    actual.uid === expected.uid &&
    actual.semanticDigest === expected.semanticDigest &&
    actual.graphDigest === expected.graphDigest
  )
}

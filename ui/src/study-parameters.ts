import type { Resource } from '@buf/prokrust_control.bufbuild_es/prokrust/api/v1alpha1/service_pb'
import type { studySelection } from './study-comparison'
import { humanLabel } from './training-diagnostics'

type Values = Record<string, number | string | boolean>
export type ParameterField = { key: string; label: string }
export type ParameterPoint = {
  candidate: number
  values: Values
  mean: number
  sd: number
  samples: number[]
  selected: boolean
}

function modelValues(model: unknown) {
  const result: Values = Object.create(null)
  function visit(value: unknown, path: string) {
    if (Array.isArray(value)) {
      value.forEach((item, i) => visit(item, `${path}[${i}]`))
    } else if (value && typeof value === 'object') {
      for (const [key, item] of Object.entries(value)) visit(item, path ? path + '.' + key : key)
    } else if (
      typeof value === 'string' ||
      typeof value === 'boolean' ||
      (typeof value === 'number' && Number.isFinite(value))
    ) {
      result[path] = value
    }
  }
  visit(model, '')
  return result
}

function label(part: string) {
  return humanLabel(part).replace(/ [A-Z]/g, (c) => c.toLowerCase())
}

export function studyParameters(selection: ReturnType<typeof studySelection>, runs: Resource[]) {
  const byUid = new Map(runs.map((run) => [run.uid, run]))
  const values = new Map<number, Values>()
  // A seed's settings are representative only if every pinned child agrees.
  for (const { candidate, trials } of selection.candidates) {
    if (
      candidate === undefined ||
      trials.length !== selection.seeds.length ||
      selection.seeds.some((seed) => !trials.some((t) => t.seed === seed))
    )
      continue
    const models = trials.map(({ run }) => {
      if (!run) return
      const child = byUid.get(run.uid)
      if (child?.name === run.name && child.spec?.model) return modelValues(child.spec.model)
    })
    const first = models[0]
    if (!first) continue
    const keys = Object.keys(first)
    if (
      keys.length &&
      models.every(
        (m) => m && Object.keys(m).length === keys.length && keys.every((k) => m[k] === first[k]),
      )
    ) {
      values.set(candidate, first)
    }
  }
  const configs = [...values.values()]
  const keys = [...new Set(configs.flatMap(Object.keys))]
  const varying = keys.filter((key) => configs.some((c) => c[key] !== configs[0]![key]))
  const constant = keys.filter((key) => !varying.includes(key))
  const labels = varying.map((key) => label(key.split('.').at(-1)!))
  const fields = varying.map((key, i) => ({
    key,
    label:
      labels.indexOf(labels[i]!) === labels.lastIndexOf(labels[i]!)
        ? labels[i]!
        : key.split('.').map(label).join(' · '),
  }))
  for (const config of configs) for (const key of constant) delete config[key]
  return { fields, values }
}

export function sensitivityGroups(
  points: ParameterPoint[],
  fields: ParameterField[],
  axis: string,
) {
  if (!fields.some((f) => f.key === axis)) return []
  const fixed = fields.filter((f) => f.key !== axis)
  const groups = new Map<string, { label: string; points: ParameterPoint[] }>()
  for (const point of points) {
    if (fields.some((f) => point.values[f.key] === undefined)) continue
    // Preserve value types and boundaries independently of the display labels.
    const key = JSON.stringify(fixed.map((f) => point.values[f.key]))
    let group = groups.get(key)
    if (!group) {
      const label = fixed.map((f) => f.label + ' ' + point.values[f.key]).join(' · ')
      group = { label: label || 'All candidates', points: [] }
      groups.set(key, group)
    }
    group.points.push(point)
  }
  for (const group of groups.values()) {
    group.points.sort((a, b) => {
      const x = a.values[axis],
        y = b.values[axis]
      return typeof x === 'number' && typeof y === 'number'
        ? x - y
        : String(x).localeCompare(String(y))
    })
  }
  return [...groups.values()]
}

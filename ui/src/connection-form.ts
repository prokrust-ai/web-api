import type { InjectionKey } from 'vue'
import { emptyValue, fieldLabel, type Schema } from './config-schemas'

export const invalidConnectionFields: InjectionKey<Set<symbol>> = Symbol(
  'Invalid connection fields',
)

type Fields = Record<string, unknown>
const object = (v: unknown): v is Fields => !!v && typeof v === 'object' && !Array.isArray(v)
const strings = (v: unknown): v is string[] =>
  Array.isArray(v) && v.every((x) => typeof x === 'string')
const annotations = [
  'title',
  'description',
  'default',
  'examples',
  '$comment',
  '$schema',
  '$id',
  'deprecated',
]
const keywords: Record<string, string[]> = {
  object: [
    'properties',
    'additionalProperties',
    'required',
    'oneOf',
    'minProperties',
    'maxProperties',
  ],
  array: ['items', 'minItems', 'maxItems', 'uniqueItems'],
  string: ['minLength', 'maxLength', 'pattern', 'format', 'enum'],
  integer: ['minimum', 'maximum', 'multipleOf', 'enum'],
  number: ['minimum', 'maximum', 'multipleOf', 'enum'],
  boolean: ['enum'],
}

type Variant = { label: string; value: string; required: string[]; forbidden: string[] }
type Choice = { field?: string; label: string; variants: Variant[] }

// Recognize only alternatives whose editable fields can be derived without guessing.
// Other compositions remain editable as JSON at this node.
function objectChoice(schema: Schema): Choice | undefined {
  const branches = schema.oneOf
  if (!Array.isArray(branches) || branches.length < 2 || !branches.every(object)) return
  const props = schema.properties || {}
  const variants: Variant[] = []
  let discriminator: string | undefined
  let presence = false
  for (const branch of branches) {
    if (
      !Object.keys(branch).every((k) =>
        ['properties', 'required', 'not', 'title', 'description'].includes(k),
      )
    )
      return
    const required = branch.required ?? []
    if (!strings(required) || !required.every((k) => Object.hasOwn(props, k))) return
    const fields = branch.properties ?? {}
    if (!object(fields)) return
    const keys = Object.keys(fields)
    const forbidden = keys.filter((k) => fields[k] === false)
    if (branch.not !== undefined) {
      const not = branch.not
      if (
        !object(not) ||
        Object.keys(not).length !== 1 ||
        !strings(not.required) ||
        not.required.length !== 1
      )
        return
      forbidden.push(not.required[0]!)
    }
    const selectors = keys.filter((k) => fields[k] !== false)
    let value: string
    if (selectors.length === 1) {
      const key = selectors[0]!
      const constraint = fields[key]
      if (
        presence ||
        !Object.hasOwn(props, key) ||
        !object(constraint) ||
        Object.keys(constraint).length !== 1 ||
        typeof constraint.const !== 'string' ||
        (discriminator && discriminator !== key)
      )
        return
      discriminator = key
      value = constraint.const
      if (props[key]?.enum && !props[key].enum.includes(value)) return
    } else {
      if (discriminator || keys.length || required.length !== 1 || branch.not !== undefined) return
      presence = true
      value = required[0]!
    }
    if (variants.some((v) => v.value === value) || forbidden.some((k) => required.includes(k)))
      return
    variants.push({
      value,
      label: typeof branch.title === 'string' ? branch.title : fieldLabel(value),
      required,
      forbidden,
    })
  }
  if (presence)
    for (const variant of variants)
      variant.forbidden = variants.filter((v) => v !== variant).map((v) => v.value)
  return {
    field: discriminator,
    label: discriminator ? fieldLabel(discriminator) : 'Configuration choice',
    variants,
  }
}

export function connectionControl(schema: Schema) {
  if (!object(schema)) return { kind: 'json' } as const
  const type = schema.type
  if (
    typeof type !== 'string' ||
    !Object.hasOwn(keywords, type) ||
    !Object.keys(schema).every(
      (k) => k === 'type' || annotations.includes(k) || keywords[type]!.includes(k),
    )
  )
    return { kind: 'json' } as const
  if (type === 'object') {
    if (schema.properties !== undefined && !object(schema.properties))
      return { kind: 'json' } as const
    const choice = objectChoice(schema)
    if (schema.oneOf !== undefined && !choice) return { kind: 'json' } as const
    return { kind: 'object', choice } as const
  }
  if (type === 'array')
    return schema.items && object(schema.items)
      ? ({ kind: 'array' } as const)
      : ({ kind: 'json' } as const)
  return { kind: 'scalar' } as const
}

export function selectedVariant(choice: Choice | undefined, data: Fields) {
  if (!choice) return
  if (choice.field && Object.hasOwn(data, choice.field))
    return choice.variants.find((v) => v.value === data[choice.field!])
  const matches = choice.variants.filter(
    (v) =>
      v.required.every((k) => Object.hasOwn(data, k)) &&
      v.forbidden.every((k) => !Object.hasOwn(data, k)),
  )
  return matches.length === 1 ? matches[0] : undefined
}

export function selectVariant(schema: Schema, choice: Choice, data: Fields, value: string) {
  const variant = choice.variants.find((v) => v.value === value)!
  const next = { ...data }
  for (const key of variant.forbidden) delete next[key]
  if (choice.field) next[choice.field] = variant.value
  else if (!Object.hasOwn(next, variant.value))
    next[variant.value] = emptyValue(schema.properties![variant.value]!)
  return next
}

import { onScopeDispose } from 'vue'

const guards = new Set<() => boolean>()

export function protectContextDraft(isDirty: () => boolean) {
  guards.add(isDirty)
  onScopeDispose(() => guards.delete(isDirty))
}

export function hasContextDraft() {
  return [...guards].some((isDirty) => isDirty())
}

import { readonly, ref } from 'vue'

export type ThemePreference = 'system' | 'light' | 'dark'
const storageKey = 'prokrust.theme'
const preference = ref<ThemePreference>('system')
export const themePreference = readonly(preference)
let systemTheme: MediaQueryList | undefined

function applyTheme() {
  const dark =
    preference.value === 'dark' || (preference.value === 'system' && !!systemTheme?.matches)
  document.documentElement.classList.toggle('dark', dark)
  document.documentElement.style.colorScheme = dark ? 'dark' : 'light'
  document
    .querySelector('meta[name="theme-color"]')
    ?.setAttribute('content', dark ? '#0a0a0b' : '#627e0d')
}

export function initializeTheme() {
  systemTheme?.removeEventListener('change', applyTheme)
  systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
  try {
    const saved = localStorage.getItem(storageKey)
    preference.value = saved === 'light' || saved === 'dark' ? saved : 'system'
  } catch {
    preference.value = 'system'
  }
  applyTheme()
  systemTheme.addEventListener('change', applyTheme)
}

export function setThemePreference(value: string) {
  if (value !== 'system' && value !== 'light' && value !== 'dark') return
  preference.value = value
  try {
    localStorage.setItem(storageKey, value)
  } catch {
    // Appearance still works when browser storage is unavailable.
  }
  applyTheme()
}

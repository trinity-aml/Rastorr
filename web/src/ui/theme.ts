import { useEffect, useSyncExternalStore } from 'react'

import { useStored } from '~/lib/stored'

export type ThemeMode = 'auto' | 'light' | 'dark'

export const THEME = 'themeMode'

const system = () => window.matchMedia('(prefers-color-scheme: dark)')

const subscribe = (update: () => void) => {
  const query = system()
  // Safari 13 has only the old names
  if (query.addEventListener) query.addEventListener('change', update)
  else query.addListener?.(update)
  return () => {
    if (query.removeEventListener) query.removeEventListener('change', update)
    else query.removeListener?.(update)
  }
}

export const useTheme = () => {
  const [mode, setMode] = useStored<ThemeMode>(THEME, 'auto')
  const isSystemDark = useSyncExternalStore(subscribe, () => system().matches)
  const theme = mode === 'light' || mode === 'dark' ? mode : isSystemDark ? 'dark' : 'light'
  return { mode, setMode, theme } as const
}

// Once in the page
export const useApplyTheme = () => {
  const { theme } = useTheme()
  useEffect(() => {
    document.documentElement.dataset.theme = theme
    const colour = getComputedStyle(document.documentElement).getPropertyValue('--panel').trim()
    document.querySelector('meta[name=theme-color]')?.setAttribute('content', colour)
  }, [theme])
}

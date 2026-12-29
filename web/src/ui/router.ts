import { useMemo, useSyncExternalStore } from 'react'

// The views have addresses like `#/torrent/<hash>/cache`, so the button "back" of a browser or a remote works.
const subscribe = (update: () => void) => {
  window.addEventListener('hashchange', update)
  return () => window.removeEventListener('hashchange', update)
}

export const address = (...parts: (string | undefined)[]) =>
  `#/${parts
    .filter(part => part !== undefined)
    .map(encodeURIComponent)
    .join('/')}`

const decode = (part: string) => {
  try {
    return decodeURIComponent(part)
  } catch {
    return part
  }
}

export const useRoute = () => {
  const hash = useSyncExternalStore(subscribe, () => window.location.hash)
  return useMemo(() => hash.replace(/^#\/?/, '').split('/').map(decode), [hash])
}

export const go = (...parts: (string | undefined)[]) => window.location.assign(address(...parts))

// Without a step in the history, as for tabs
export const replace = (...parts: (string | undefined)[]) => window.location.replace(address(...parts))

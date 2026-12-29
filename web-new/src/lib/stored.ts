import { useCallback, useSyncExternalStore } from 'react'

const CHANGED = 'torrserver-stored-changed'

export const readStored = <T>(key: string, initial: T): T => {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? 'null') as T) ?? initial
  } catch {
    // the old page kept some texts as they are
    return typeof initial === 'string' ? ((localStorage.getItem(key) ?? initial) as T) : initial
  }
}

export const writeStored = (key: string, value: unknown) => {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    // no room or not allowed: it is only a convenience
  }
  window.dispatchEvent(new Event(CHANGED))
}

const subscribe = (update: () => void) => {
  window.addEventListener(CHANGED, update)
  window.addEventListener('storage', update)
  return () => {
    window.removeEventListener(CHANGED, update)
    window.removeEventListener('storage', update)
  }
}

const textOf = (key: string) => {
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

type Wide<T> = T extends boolean ? boolean : T extends number ? number : T

// Like `useState` for numbers, texts and switches, but the browser remembers the value and every part of the
// page sees a change.
export const useStored = <T extends string | number | boolean>(key: string, initial: T) => {
  useSyncExternalStore(subscribe, () => textOf(key))
  const store = useCallback((next: Wide<T>) => writeStored(key, next), [key])
  return [readStored(key, initial) as Wide<T>, store] as const
}

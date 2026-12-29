import { useCallback, useState } from 'react'

const read = (key, initial) => {
  try {
    return JSON.parse(localStorage.getItem(key)) ?? initial
  } catch {
    return initial
  }
}

// Like `useState`, but the browser remembers the value.
const useStoredState = (key, initial) => {
  const [value, setValue] = useState(() => read(key, initial))
  const store = useCallback(
    next => {
      setValue(next)
      localStorage.setItem(key, JSON.stringify(next))
    },
    [key],
  )
  return [value, store]
}

export default useStoredState

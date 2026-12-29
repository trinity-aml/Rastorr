import { useEffect, useState } from 'react'

const PLAYER_SETTINGS_EVENT = 'torrserver-player-settings-changed'

const readPreference = (key, defaultValue) => {
  const value = localStorage.getItem(key)
  return value === null ? defaultValue : JSON.parse(value)
}

export const notifyPlayerSettingsChanged = () => {
  window.dispatchEvent(new Event(PLAYER_SETTINGS_EVENT))
}

// What the user has chosen in the settings of the players
export const usePlayerPreference = (key, defaultValue) => {
  const [value, setValue] = useState(() => readPreference(key, defaultValue))

  useEffect(() => {
    const update = event => {
      if (event.type === 'storage' && event.key && event.key !== key) return
      setValue(readPreference(key, defaultValue))
    }

    window.addEventListener(PLAYER_SETTINGS_EVENT, update)
    window.addEventListener('storage', update)
    return () => {
      window.removeEventListener(PLAYER_SETTINGS_EVENT, update)
      window.removeEventListener('storage', update)
    }
  }, [defaultValue, key])

  return value
}

export const useBooleanPlayerPreference = (key, defaultValue = false) => usePlayerPreference(key, defaultValue)

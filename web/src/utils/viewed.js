import isEqual from 'lodash/isEqual'
import { useEffect, useState } from 'react'

import { viewedHost } from './Hosts'

const CHANGED = 'torrserver-viewed-changed'
// Other devices change it as well
const REFRESH = 60 * 1000
const NONE = []

const post = (body, options) => fetch(viewedHost(), { method: 'POST', body: JSON.stringify(body), ...options })

export const notifyViewedChanged = () => window.dispatchEvent(new Event(CHANGED))

// It has to go on when the page is closed
const change = async body => {
  try {
    await post(body, { keepalive: true })
  } catch {
    // the list shows what the server knows
  }
  notifyViewedChanged()
}

// `timecode` is the position in seconds, 0 for a file that was watched to the end.
export const setViewed = (hash, fileId, timecode = 0) =>
  change({ action: 'set', hash, file_index: fileId, timecode: Math.floor(timecode) })

export const removeViewed = (hash, fileId) => change({ action: 'rem', hash, file_index: fileId })
export const removeAllViewed = hash => removeViewed(hash, -1)

// The viewed files of a torrent, or of all without a hash: `{ hash, file_index, timecode }`.
export const useViewed = hash => {
  const [viewed, setList] = useState(NONE)

  useEffect(() => {
    let isActive = true
    let latest = 0
    const load = () => {
      latest += 1
      const number = latest
      post({ action: 'list', ...(hash && { hash }) })
        .then(answer => answer.json())
        .then(list => {
          // an older answer may come after a newer one
          if (!isActive || number !== latest) return
          const found = Array.isArray(list) ? list : NONE
          setList(known => (isEqual(known, found) ? known : found))
        })
        .catch(() => {})
    }

    load()
    const timer = window.setInterval(() => !document.hidden && load(), REFRESH)
    window.addEventListener(CHANGED, load)
    // another program may have played something
    window.addEventListener('focus', load)
    return () => {
      isActive = false
      window.clearInterval(timer)
      window.removeEventListener(CHANGED, load)
      window.removeEventListener('focus', load)
    }
  }, [hash])

  return viewed
}

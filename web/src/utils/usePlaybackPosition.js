import { useCallback, useEffect, useRef, useState } from 'react'

import { settingsHost, viewedHost } from './Hosts'
import { notifyViewedChanged, setViewed } from './viewed'

// Seconds
const SAVE_EVERY = 15
const SMALLEST_CHANGE = 5
// The very beginning is not worth remembering
const BEGINNING = 15
// What is left then are the credits
const END = 0.95
// The film does not wait any longer to learn where to start
const LONGEST_WAIT = 3

const post = (url, body) => fetch(url, { method: 'POST', body: JSON.stringify(body) })

const load = async (hash, fileId) => {
  const answers = await Promise.all([
    post(settingsHost(), { action: 'get' }),
    post(viewedHost(), { action: 'list', hash }),
  ])
  const [settings, viewed] = await Promise.all(answers.map(answer => answer.json()))
  const file = (viewed || []).find(item => item.file_index === fileId)
  return { isKept: Boolean(settings.TrackTimecode), position: file?.timecode || 0 }
}

export const isNearEnd = (position, duration) => duration > 0 && position >= duration * END

// Remembers how far a film was watched, if the setting `TrackTimecode` is on. Returns where to start:
// `undefined` until it is known, 0 for the beginning. `getTime` returns the present position.
// A film that is over has the position 0: there is nothing to go on with.
const usePlaybackPosition = ({ hash, fileId, isOpen, isPlaying, getTime, getDuration }) => {
  const [start, setStart] = useState()
  const isKept = useRef(false)
  const saved = useRef(0)
  const latest = useRef({ getTime, getDuration })

  useEffect(() => {
    latest.current = { getTime, getDuration }
  })

  const save = useCallback(
    smallestChange => {
      const time = latest.current.getTime()
      // without a time nothing is playing yet
      if (!isKept.current || !time || !(Math.abs(time - saved.current) >= smallestChange)) return
      saved.current = time
      setViewed(hash, fileId, isNearEnd(time, latest.current.getDuration?.()) ? 0 : time)
    },
    [hash, fileId],
  )

  useEffect(() => {
    if (!isOpen) return undefined
    if (!hash || fileId === undefined) {
      setStart(0)
      return undefined
    }

    let isActive = true
    let hasBegun = false
    const begin = position => {
      if (!isActive || hasBegun) return
      hasBegun = true
      saved.current = position
      setStart(position)
    }
    const timer = window.setTimeout(() => begin(0), LONGEST_WAIT * 1000)
    load(hash, fileId).then(
      ({ isKept: isOn, position }) => {
        if (isActive) isKept.current = isOn
        begin(isOn && position > BEGINNING ? position : 0)
      },
      () => begin(0),
    )

    const onPageHide = () => save(SMALLEST_CHANGE)
    window.addEventListener('pagehide', onPageHide)
    return () => {
      isActive = false
      window.clearTimeout(timer)
      window.removeEventListener('pagehide', onPageHide)
      save(SMALLEST_CHANGE)
      // the server has marked it by itself when the film began
      notifyViewedChanged()
      isKept.current = false
      setStart(undefined)
    }
  }, [hash, fileId, isOpen, save])

  useEffect(() => {
    if (!isPlaying) return undefined
    const timer = window.setInterval(() => save(SAVE_EVERY / 2), SAVE_EVERY * 1000)
    return () => {
      window.clearInterval(timer)
      save(SMALLEST_CHANGE)
    }
  }, [isPlaying, save])

  return start
}

export default usePlaybackPosition

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'

import { post, urls } from './api'
import type { Settings, ViewedFile } from './types'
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

const load = async (hash: string, file: number) => {
  const [settings, viewed] = await Promise.all([
    post<Settings>(urls.settings(), { action: 'get' }),
    post<ViewedFile[] | null>(urls.viewed(), { action: 'list', hash }),
  ])
  const known = (viewed || []).find(item => item.file_index === file)
  return { isKept: Boolean(settings.TrackTimecode), position: known?.timecode || 0 }
}

export const isNearEnd = (position: number, duration: number) => duration > 0 && position >= duration * END

interface Playing {
  hash: string
  file: number
  isPlaying: boolean
  // seconds, 0 as long as nothing is known
  getTime: () => number
  getDuration: () => number
}

// Remembers how far a film was watched, if the setting `TrackTimecode` is on. Returns where to start: `undefined` until
// it is known, 0 for the beginning. A film that is over has the position 0: there is nothing to go on with.
export const usePlaybackPosition = ({ hash, file, isPlaying, getTime, getDuration }: Playing) => {
  const [start, setStart] = useState<number>()
  const isKept = useRef(false)
  const saved = useRef(0)
  const latest = useRef({ getTime, getDuration })

  useLayoutEffect(() => {
    latest.current = { getTime, getDuration }
  })

  const save = useCallback(
    (smallestChange: number) => {
      const time = latest.current.getTime()
      // without a time nothing is playing yet
      if (!isKept.current || !time || !(Math.abs(time - saved.current) >= smallestChange)) return
      saved.current = time
      setViewed(hash, file, isNearEnd(time, latest.current.getDuration()) ? 0 : time)
    },
    [hash, file],
  )

  useEffect(() => {
    let isActive = true
    let hasBegun = false
    const begin = (position: number) => {
      if (!isActive || hasBegun) return
      hasBegun = true
      saved.current = position
      setStart(position)
    }
    const timer = window.setTimeout(() => begin(0), LONGEST_WAIT * 1000)
    load(hash, file).then(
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
  }, [hash, file, save])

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

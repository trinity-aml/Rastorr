import Hls, { type MediaPlaylist } from 'hls.js'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'

import { isRefusal } from '~/lib/gstreamer'

const canPlayHls = (video: HTMLVideoElement) =>
  Boolean(video.canPlayType('application/vnd.apple.mpegurl') || video.canPlayType('application/x-mpegURL'))

// The number of the sound track in the address of a playlist
const audioInAddress = (address?: string) => Number(/[?&]audio=(\d+)/.exec(address || '')?.[1] ?? -1)

interface Stream {
  // '' if the browser plays the file itself
  source: string
  // seconds, `undefined` until it is known
  start?: number
  video: HTMLVideoElement | null
  // with `true` if the server cannot convert this film at all
  onFailed: (isRefused: boolean) => void
}

// Plays what GStreamer converts on the server, as HLS.
export const useHls = ({ source, start, video, onFailed }: Stream) => {
  const player = useRef<Hls | null>(null)
  const [tracks, setTracks] = useState<MediaPlaylist[]>([])
  const [track, setTrack] = useState(-1)
  // the server says which sound it has taken itself
  const [servedAudio, setServedAudio] = useState(-1)
  // subtitles that stay with another sound
  const kept = useRef(-1)
  const latest = useRef(onFailed)

  useLayoutEffect(() => {
    latest.current = onFailed
  })

  useEffect(() => {
    if (!source || !video || start === undefined) return undefined
    if (!Hls.isSupported()) {
      if (!canPlayHls(video)) {
        latest.current(false)
        return undefined
      }
      video.src = source
      video.load()
      void video.play()?.catch(() => {})
      return () => {
        video.pause()
        video.removeAttribute('src')
        video.load()
      }
    }

    const hls = new Hls({
      // -1 is the beginning; the film is converted from there on
      startPosition: start || -1,
      // After a jump the server has to load that place and to convert it before the first byte is there. The usual
      // 10 seconds are too short for it: asking again would only make it begin anew.
      fragLoadPolicy: {
        default: {
          maxTimeToFirstByteMs: 30000,
          maxLoadTimeMs: 120000,
          timeoutRetry: { maxNumRetry: 4, retryDelayMs: 0, maxRetryDelayMs: 0 },
          errorRetry: { maxNumRetry: 6, retryDelayMs: 1000, maxRetryDelayMs: 8000 },
        },
      },
    })
    player.current = hls
    // Until the beginning of a file is loaded the server answers with an error, which can take half a minute.
    let retries = 15
    let timer = 0
    const fail = (isRefused = false) => {
      hls.stopLoad()
      latest.current(isRefused)
    }
    hls.on(Hls.Events.MANIFEST_PARSED, (_, { subtitleTracks, levels }) => {
      setTracks(subtitleTracks || [])
      setTrack(hls.subtitleTrack)
      setServedAudio(audioInAddress(levels?.[0]?.url?.[0]))
      void video.play()?.catch(() => {})
    })
    hls.on(Hls.Events.SUBTITLE_TRACKS_UPDATED, (_, { subtitleTracks = [] }) => {
      setTracks(subtitleTracks)
      const wanted = kept.current
      if (wanted < 0 || wanted >= subtitleTracks.length) return
      kept.current = -1
      hls.subtitleDisplay = true
      hls.subtitleTrack = wanted
    })
    hls.on(Hls.Events.SUBTITLE_TRACK_SWITCH, (_, { id }) => setTrack(id))
    hls.on(Hls.Events.ERROR, (_, { fatal, type, details, networkDetails, response }) => {
      if (response?.code === 404 && !String(details).startsWith('manifest') && retries > 0) {
        // The server has forgotten a film that stood still for long, and has to open it again. To ask for the same
        // once more, as hls.js does for half a minute, is of no use.
        retries -= 1
        hls.config.startPosition = video.currentTime
        hls.detachMedia()
        hls.loadSource(source)
        hls.attachMedia(video)
        return
      }
      if (!fatal) return
      if (type === Hls.ErrorTypes.MEDIA_ERROR) {
        hls.recoverMediaError()
      } else if (type !== Hls.ErrorTypes.NETWORK_ERROR) {
        fail()
      } else if (!String(details).startsWith('manifest')) {
        hls.startLoad()
      } else if (isRefusal((networkDetails as XMLHttpRequest | undefined)?.responseText)) {
        fail(true)
      } else if (retries > 0) {
        retries -= 1
        timer = window.setTimeout(() => hls.loadSource(source), 2000)
      } else {
        fail()
      }
    })
    hls.loadSource(source)
    hls.attachMedia(video)

    return () => {
      window.clearTimeout(timer)
      player.current = null
      hls.destroy()
      setTracks([])
      setTrack(-1)
    }
  }, [source, start, video])

  return {
    tracks,
    track,
    servedAudio,
    // hls.js deals with errors of the video itself
    hasOwnErrors: () => Boolean(player.current),
    keepTrack: () => {
      kept.current = track
    },
    chooseTrack: (index: number) => {
      if (player.current) {
        player.current.subtitleDisplay = index >= 0
        player.current.subtitleTrack = index
      }
      setTrack(index)
    },
  }
}

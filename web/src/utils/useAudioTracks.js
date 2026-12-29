import { useEffect, useState } from 'react'

import { audioTracksOf } from './audioTracks'
import { gstreamerProbeUrl } from './GStreamer'

const NONE = []

// The sound tracks of a file that GStreamer converts.
const useAudioTracks = (hash, fileId, isWanted) => {
  const [tracks, setTracks] = useState(NONE)

  useEffect(() => {
    if (!isWanted || !hash || fileId === undefined) return undefined
    const request = new AbortController()
    fetch(gstreamerProbeUrl(hash, fileId), { signal: request.signal })
      .then(answer => (answer.ok ? answer.json() : null))
      .then(probe => setTracks(audioTracksOf(probe)))
      .catch(() => {})
    return () => {
      request.abort()
      setTracks(NONE)
    }
  }, [hash, fileId, isWanted])

  return tracks
}

export default useAudioTracks

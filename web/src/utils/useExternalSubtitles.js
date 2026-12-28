import { useEffect, useState } from 'react'

import { getTorrServerHost, subsHost } from './Hosts'

const NONE = []

// The subtitle files that lie next to a film, as WebVTT: browsers know nothing else. Each has `src`,
// `lang` and `name`.
const useExternalSubtitles = (hash, fileId, isWanted) => {
  const [tracks, setTracks] = useState(NONE)

  useEffect(() => {
    if (!isWanted || !hash || fileId === undefined) return undefined

    let isActive = true
    fetch(subsHost(hash, fileId))
      .then(response => (response.ok ? response.json() : NONE))
      .then(found => {
        if (!isActive || !Array.isArray(found)) return
        setTracks(
          found.map(({ url, lang, title, name }) => ({
            src: `${getTorrServerHost()}${url}`,
            lang: lang === 'und' ? '' : lang,
            name: title || name,
          })),
        )
      })
      .catch(() => {})
    return () => {
      isActive = false
      setTracks(NONE)
    }
  }, [hash, fileId, isWanted])

  return tracks
}

export default useExternalSubtitles

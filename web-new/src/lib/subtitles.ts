import { useEffect, useState } from 'react'

import { at, get, urls } from './api'

export interface SubtitleFile {
  src: string
  lang: string
  name: string
}

const NONE: SubtitleFile[] = []

// The subtitle files that lie next to a film, as WebVTT: browsers know nothing else.
export const useSubtitleFiles = (hash: string, file: number) => {
  const [tracks, setTracks] = useState(NONE)

  useEffect(() => {
    const request = new AbortController()
    get<{ url: string; lang: string; title?: string; name: string }[]>(
      urls.subtitles(hash, file),
      undefined,
      request.signal,
    )
      .then(found => {
        if (request.signal.aborted || !Array.isArray(found)) return
        setTracks(
          found.map(({ url, lang, title, name }) => ({
            src: at(url.replace(/^\//, '')),
            lang: lang === 'und' ? '' : lang,
            name: title || name,
          })),
        )
      })
      .catch(() => {})
    return () => {
      request.abort()
      setTracks(NONE)
    }
  }, [hash, file])

  return tracks
}

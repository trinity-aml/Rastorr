import { useMemo } from 'react'

import { canPlayHere, filesOf } from './files'
import { useGstRuntime, type GstRuntime } from './gstreamer'
import type { Torrent, TorrentFile, ViewedFile } from './types'
import { useViewed } from './viewed'
import { readWatchHistory, type Watched } from './watchHistory'

export interface Unfinished {
  torrent: Torrent
  file: TorrentFile
  // seconds
  position: number
  // 0 if it is not known
  duration: number
  time: number
}

// Seconds. Less is not worth going on with
const BEGINNING = 15

const isLeft = ({ timecode = 0 }: ViewedFile) => timecode > BEGINNING

// The file of a torrent that was left in the middle. A file with a mark but no position was watched to the end, or by
// a program that does not tell.
const leftFile = (files: ViewedFile[], lastHere?: number) => {
  const last = files.find(file => file.file_index === lastHere)
  if (last && isLeft(last)) return last
  // who has watched a later one is done with those before
  const latest = files.reduce((a, b) => (b.file_index > a.file_index ? b : a))
  return isLeft(latest) ? latest : undefined
}

interface Known {
  torrents?: Torrent[]
  viewed: ViewedFile[]
  history: Record<string, Watched>
  runtime: GstRuntime
}

// What was not watched to the end, the last played first
export const unfinishedFiles = ({ torrents, viewed, history, runtime }: Known): Unfinished[] => {
  const byHash = new Map<string, ViewedFile[]>()
  viewed.forEach(file => {
    const known = byHash.get(file.hash)
    if (known) known.push(file)
    else byHash.set(file.hash, [file])
  })

  return (torrents || [])
    .flatMap(torrent => {
      const known = byHash.get(torrent.hash)
      const left = known && leftFile(known, history[torrent.hash]?.file)
      const file = left && filesOf(torrent).find(({ id }) => id === left.file_index)
      if (!file || !canPlayHere(file, runtime)) return []
      const { time = 0, duration = 0, file: lastHere } = history[torrent.hash] || {}
      return [{ torrent, file, position: left.timecode || 0, time, duration: lastHere === file.id ? duration : 0 }]
    })
    .sort((a, b) => b.time - a.time || (b.torrent.timestamp || 0) - (a.torrent.timestamp || 0))
}

export const useContinueWatching = (torrents?: Torrent[]) => {
  const viewed = useViewed()
  const runtime = useGstRuntime()
  return useMemo(
    () => unfinishedFiles({ torrents, viewed, history: readWatchHistory(), runtime }),
    [torrents, viewed, runtime],
  )
}

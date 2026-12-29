import { useMemo } from 'react'

import { useGStreamerRuntime } from './GStreamer'
import { canPlayHere, playerOf, torrentFiles } from './torrentFiles'
import { useViewed } from './viewed'
import { readWatchHistory } from './watchHistory'

// Seconds. Less is not worth going on with
const BEGINNING = 15

// The file of a torrent that was left in the middle, or undefined. A file with a mark but no position
// was watched to the end, or by a program that does not tell.
const leftFile = (files, lastHere) => {
  const isLeft = ({ timecode }) => timecode > BEGINNING
  const last = files.find(file => file.file_index === lastHere)
  if (last && isLeft(last)) return last
  // who has watched a later one is done with those before
  const latest = files.reduce((a, b) => (b.file_index > a.file_index ? b : a))
  return isLeft(latest) ? latest : undefined
}

// What was not watched to the end: `{ torrent, file, position }`, the last played first.
export const unfinishedFiles = ({ torrents, viewed, history, gstRuntime }) => {
  const byHash = new Map()
  viewed.forEach(file => byHash.set(file.hash, [...(byHash.get(file.hash) || []), file]))

  return (torrents || [])
    .flatMap(torrent => {
      const known = byHash.get(torrent.hash)
      const left = known && leftFile(known, history[torrent.hash]?.file)
      const file = left && torrentFiles(torrent).find(({ id }) => id === left.file_index)
      if (!file || !canPlayHere(playerOf(torrent.hash, file, gstRuntime))) return []
      return [{ torrent, file, position: left.timecode, time: history[torrent.hash]?.time || 0 }]
    })
    .sort((a, b) => b.time - a.time || (b.torrent.timestamp || 0) - (a.torrent.timestamp || 0))
}

const useContinueWatching = torrents => {
  const viewed = useViewed()
  const gstRuntime = useGStreamerRuntime()
  return useMemo(
    () => unfinishedFiles({ torrents, viewed, history: readWatchHistory(), gstRuntime }),
    [torrents, viewed, gstRuntime],
  )
}

export default useContinueWatching

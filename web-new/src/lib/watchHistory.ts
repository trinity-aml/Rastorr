import { readStored, writeStored } from './stored'

const KEY = 'watchHistory'
const MOST = 200

export interface Watched {
  file: number
  time: number
  audio?: number
  // of the file in seconds, once it is known
  duration?: number
}

// What this browser played last of each torrent, by hash. The server keeps how far a file was watched, but neither
// when nor with which sound.
export const readWatchHistory = () => readStored<Record<string, Watched>>(KEY, {})

// Without `audio` the sound that was chosen before stays: the files of a torrent have the same tracks.
export const noteWatched = (hash: string, file: number, audio?: number) => {
  const { [hash]: known, ...others } = readWatchHistory()
  const latest = Object.entries(others)
    .sort(([, a], [, b]) => b.time - a.time)
    .slice(0, MOST - 1)
  const duration = known?.file === file ? known.duration : undefined
  const entry = { file, time: Date.now(), audio: audio ?? known?.audio, duration }
  writeStored(KEY, { [hash]: entry, ...Object.fromEntries(latest) })
}

export const noteDuration = (hash: string, file: number, duration: number) => {
  const history = readWatchHistory()
  if (history[hash]?.file !== file || !Number.isFinite(duration)) return
  writeStored(KEY, { ...history, [hash]: { ...history[hash], duration: Math.round(duration) } })
}

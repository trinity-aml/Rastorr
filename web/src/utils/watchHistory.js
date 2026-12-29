const KEY = 'watchHistory'
const MOST = 200

// What this browser played last of each torrent, by hash: `{ file, time, audio }`. The server keeps
// how far a file was watched, but neither when nor with which sound.
export const readWatchHistory = () => {
  try {
    return JSON.parse(localStorage.getItem(KEY)) || {}
  } catch {
    return {}
  }
}

// Without `audio` the sound that was chosen before stays: the files of a torrent have the same tracks.
export const noteWatched = (hash, file, audio) => {
  const { [hash]: known, ...others } = readWatchHistory()
  const latest = Object.entries(others)
    .sort(([, a], [, b]) => b.time - a.time)
    .slice(0, MOST - 1)
  const entry = { file, time: Date.now(), audio: audio ?? known?.audio }
  try {
    localStorage.setItem(KEY, JSON.stringify({ [hash]: entry, ...Object.fromEntries(latest) }))
  } catch {
    // no room or not allowed: it is only a convenience
  }
}

import ptt from 'parse-torrent-title'

import { fileLink } from './ExternalPlayers'
import { canBrowserPlay } from './GoogleCast'
import { gstreamerHeartbeatUrl, gstreamerMasterUrl, gstreamerReleaseUrl, shouldUseGStreamerPlayer } from './GStreamer'

const baseName = path => path.split('\\').pop().split('/').pop()

const savedFiles = data => {
  if (!data) return []
  try {
    return JSON.parse(data).TorrServer?.Files || []
  } catch {
    return []
  }
}

// The files of a torrent of the list, also if it is not running. Empty if they are not known yet.
export const torrentFiles = ({ file_stats: files, data }) => (files?.length ? files : savedFiles(data))

// S01E02, or '' if the name does not say it
export const episodeCode = path => {
  const { season, episode } = ptt.parse(baseName(path))
  const code = (letter, number) => (Number(number) ? `${letter}${String(number).padStart(2, '0')}` : '')
  return `${code('S', season)}${code('E', episode)}`
}

export const episodeLabel = (path, index) => {
  const name = baseName(path)
  const title = ptt.parse(name).title || name.replace(/\.[^/.]+$/, '')
  const code = episodeCode(path)
  return code ? `${code} - ${title}` : `${index + 1}. ${title}`
}

// What `VideoPlayer` needs to play a file.
export const playerOf = (hash, file, gstRuntime) => {
  const hls = shouldUseGStreamerPlayer(file.path, gstRuntime)
  const downloadSrc = fileLink(hash, file)
  return {
    key: `${file.id}:${hls ? 'gst' : 'stream'}`,
    videoSrc: hls ? gstreamerMasterUrl(hash, file.id) : downloadSrc,
    downloadSrc,
    hls,
    heartbeatSrc: hls ? gstreamerHeartbeatUrl(hash) : '',
    releaseSrc: hls ? gstreamerReleaseUrl(hash) : '',
  }
}

export const canPlayHere = ({ hls, videoSrc }) => hls || canBrowserPlay(videoSrc)

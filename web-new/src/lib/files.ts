import { getMimeType } from './mime'
import { gstHeartbeat, gstMaster, gstRelease, needsGStreamer, type GstRuntime } from './gstreamer'
import { fileLink } from './players'
import type { Torrent, TorrentFile } from './types'

// Films and sound. The server has the same list for its playlists.
const PLAYABLE = new Set(
  (
    '3g2 3gp aaf asf avchd avi drc dv flv iso m2ts m2v m4p m4v mk3d mkv mng mov mp2 mp4 mpe mpeg mpg mpv mts mxf nsv ' +
    'ogv qt rm rmvb roq svi ts vob webm wmv yuv aac ac3 aiff ape au dff dsf flac gsm it m3u m4a mid mod mp3 mpa mpga ' +
    'oga ogg opus pls ra s3m sid spx wav weba wma wv wvc xm'
  ).split(' '),
)

export const isPlayable = ({ path }: Pick<TorrentFile, 'path'>) =>
  path.includes('.') && PLAYABLE.has(path.split('.').pop()!.toLowerCase())

const savedFiles = (data?: string): TorrentFile[] => {
  try {
    return JSON.parse(data || '{}').TorrServer?.Files || []
  } catch {
    return []
  }
}

// The files of a torrent of the list, also if it is not running. Empty if they are not known yet.
export const filesOf = ({ file_stats: files, data }: Pick<Torrent, 'file_stats' | 'data'>) =>
  files?.length ? files : savedFiles(data)

export const playableFiles = (torrent: Pick<Torrent, 'file_stats' | 'data'>) => filesOf(torrent).filter(isPlayable)

export interface Source {
  // what the page plays
  video: string
  // the file as it is, for downloads and other programs
  file: string
  hls: boolean
  heartbeat: string
  release: string
}

export const sourceOf = (
  hash: string,
  file: Pick<TorrentFile, 'id' | 'path'>,
  runtime: GstRuntime,
  audio?: number,
): Source => {
  const hls = needsGStreamer(file.path, runtime)
  const link = fileLink(hash, file)
  return {
    video: hls ? gstMaster(hash, file.id, audio) : link,
    file: link,
    hls,
    heartbeat: hls ? gstHeartbeat(hash) : '',
    release: hls ? gstRelease(hash) : '',
  }
}

const canBrowserPlay = (path: string) => Boolean(document.createElement('video').canPlayType(getMimeType(path)))

// Whether the page can play a file, by itself or with GStreamer on the server
export const canPlayHere = (file: Pick<TorrentFile, 'path'>, runtime: GstRuntime) =>
  needsGStreamer(file.path, runtime) || canBrowserPlay(file.path)

import { useQuery } from '@tanstack/react-query'

import { at, get, urls } from './api'

export interface GstRuntime {
  built_in: boolean
  config?: Record<string, unknown>
  // the server has not answered yet
  isUnknown?: boolean
}

const NONE: GstRuntime = { built_in: false }
const UNKNOWN: GstRuntime = { built_in: false, isUnknown: true }

export const GST_KEY = ['gstreamer']

export const useGstRuntime = () =>
  useQuery({
    queryKey: GST_KEY,
    queryFn: () => get<GstRuntime>(urls.gst()).catch(() => NONE),
    staleTime: 60_000,
  }).data || UNKNOWN

const extension = (path: string) => /\.([^./?]+)(?:\?.*)?$/.exec(path)?.[1].toLowerCase() || ''

export const needsGStreamer = (path: string, runtime?: GstRuntime) => {
  if (!runtime?.built_in) return false
  const type = extension(path)
  return ['mkv', 'mk3d', 'webm'].includes(type) || (type === 'avi' && Boolean(runtime.config?.TranscodeAVI))
}

// What the server says when asking again is of no use, and only the browser itself may still play the film
export const isRefusal = (message = '') => /^unsupported |runtime is unavailable|tone mapping/i.test(message)

// One task of the server has one place where it plays. Two players of a torrent would drag it back and forth,
// so every tab asks for a task of its own.
const SESSION = 'gstSessionId'

export const gstSession = () => {
  try {
    let id = sessionStorage.getItem(SESSION)
    if (!id) {
      id = Math.random().toString(36).slice(2, 12)
      sessionStorage.setItem(SESSION, id)
    }
    return id
  } catch {
    // a private window: one task for all, as without this
    return ''
  }
}

const taskOf = (hash: string) => encodeURIComponent(gstSession() ? `${hash}.${gstSession()}` : hash)

// Without a track the server takes the one in the language from the settings.
export const gstMaster = (hash: string, file: number, audio = -1) => {
  const session = gstSession()
  return at(`gst/${hash}/master.m3u8?index=${file}&audio=${audio}${session && `&sid=${session}`}`)
}

export const gstProbe = (hash: string, file: number) => at(`gst/${hash}/probe?index=${file}`)
export const gstHeartbeat = (hash: string) => at(`gst/${taskOf(hash)}/heartbeat`)

// Ends the task of this tab. The torrent stays as long as the settings say.
export const gstRelease = (hash: string) => (gstSession() ? at(`gst/remove?hash=${taskOf(hash)}&drop=false`) : '')

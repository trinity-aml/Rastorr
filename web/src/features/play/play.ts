import type { Torrent, TorrentFile } from '~/lib/types'
import { createStore } from '~/ui/store'

export interface Request {
  torrent: Pick<Torrent, 'hash' | 'title' | 'name' | 'file_stats' | 'data' | 'poster'>
  // without it the user is asked if there are several
  file?: TorrentFile
  // goes on with the sound of the last time
  isResumed?: boolean
}

export interface Playing extends Request {
  file: TorrentFile
  // the number of the sound track for the server
  audio?: number
}

export const request = createStore<Request | null>(null)
export const playing = createStore<Playing | null>(null)

// What the buttons Play do: `PlayHost` finds out the rest.
export const play = (wanted: Request) => request.set(wanted)

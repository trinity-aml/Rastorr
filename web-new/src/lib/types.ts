export interface TorrentFile {
  id: number
  path: string
  length: number
}

// A torrent as the server lists it
export interface Torrent {
  hash: string
  title: string
  name?: string
  poster?: string
  category?: string
  // what a client has stored with it, may hold the list of the files
  data?: string
  timestamp?: number
  stat: number
  torrent_size?: number
  download_speed?: number
  upload_speed?: number
  active_peers?: number
  total_peers?: number
  connected_seeders?: number
  file_stats?: TorrentFile[]
  bit_rate?: string | number
  torrs_hash?: string
}

export const [GETTING_INFO, PRELOAD, WORKING, CLOSED, IN_DB] = [1, 2, 3, 4, 5]

export interface CachePiece {
  Id: number
  Length: number
  Size: number
  Completed: boolean
  Priority: number
}

export interface CacheReader {
  Start: number
  End: number
  Reader: number
}

// The answer of `/cache`
export interface CacheState {
  Capacity?: number
  Filled?: number
  PiecesLength?: number
  PiecesCount?: number
  Pieces?: Record<number, CachePiece>
  Readers?: CacheReader[]
  Torrent?: Torrent
}

export interface ViewedFile {
  hash: string
  file_index: number
  timecode?: number
}

export type Translate = (key: string, values?: Record<string, unknown>) => string

// The settings of the server; the page passes on what it does not know
export interface Settings {
  CacheSize: number
  ReaderReadAHead: number
  PreloadCache: number
  EnableTorznabSearch?: boolean
  TorznabUrls?: TorznabServer[]
  EnableRutorSearch?: boolean
  EnableJacRedSearch?: boolean
  TrackTimecode?: boolean
  [name: string]: unknown
}

export interface TorznabServer {
  Host: string
  Key: string
  Name?: string
  Categories?: string
}

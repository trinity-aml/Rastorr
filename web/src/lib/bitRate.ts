import { useQuery } from '@tanstack/react-query'

import { get, urls } from './api'
import type { Torrent } from './types'

// Bits per second of what was preloaded last in a torrent
const rates = new Map<string, number>()

const HOUR = 60 * 60 * 1000

// To be called with every list of the torrents: the server tells the bit rate only during a preload.
export const rememberBitRates = (torrents: Torrent[]) => {
  const known = new Set(torrents.map(({ hash }) => hash))
  rates.forEach((_, hash) => !known.has(hash) && rates.delete(hash))
  torrents.forEach(({ hash, bit_rate: rate }) => Number(rate) && rates.set(hash, Number(rate)))
}

// The bit rate of what is watched, 0 if it is not known. With `file` the server is asked once for that of the
// file, which needs ffprobe. That reads the file and starts the torrent, so only with `isWatched`.
export const useBitRate = (hash: string, file?: number, isWatched = false) => {
  const known = rates.get(hash)
  const { data } = useQuery({
    queryKey: ['bitRate', hash, file],
    queryFn: async () =>
      Number((await get<{ format?: { bit_rate?: string } }>(urls.mediaInfo(hash, file!))).format?.bit_rate) || 0,
    enabled: file !== undefined && isWatched && !known,
    staleTime: Infinity,
    gcTime: HOUR,
    retry: false,
  })
  return known || data || 0
}

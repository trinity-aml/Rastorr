import { useQuery } from '@tanstack/react-query'

import { get, urls } from './api'
import type { Torrent } from './types'

// Bits per second of what was preloaded last in a torrent
const rates = new Map<string, number>()

// To be called with every list of the torrents: the server tells the bit rate only during a preload.
export const rememberBitRates = (torrents?: Torrent[]) =>
  torrents?.forEach(({ hash, bit_rate: rate }) => Number(rate) && rates.set(hash, Number(rate)))

// The bit rate of what is watched, 0 if it is not known. With `file` the server is asked once for that of the
// file, which needs ffprobe.
export const useBitRate = (hash: string, file?: number) => {
  const known = rates.get(hash)
  const { data } = useQuery({
    queryKey: ['bitRate', hash, file],
    queryFn: async () =>
      Number((await get<{ format?: { bit_rate?: string } }>(urls.mediaInfo(hash, file!))).format?.bit_rate) || 0,
    enabled: file !== undefined && !known,
    staleTime: Infinity,
    gcTime: Infinity,
    retry: false,
  })
  return known || data || 0
}

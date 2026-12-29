import axios from 'axios'
import { useQuery } from 'react-query'

import { mediaInfoHost } from './Hosts'

// Bits per second of what was preloaded last in a torrent
const rates = new Map()

// To be called with every list of the torrents: the server tells the bit rate only during a preload.
export const rememberBitRates = torrents =>
  torrents?.forEach(({ hash, bit_rate: rate }) => Number(rate) && rates.set(hash, Number(rate)))

// The bit rate of what is watched, 0 if it is not known. With `fileId` the server is asked once for that
// of the file, which needs ffprobe.
export const useBitRate = (hash, fileId) => {
  const known = rates.get(hash)
  const { data } = useQuery(
    ['bitRate', hash, fileId],
    async () => Number((await axios.get(mediaInfoHost(hash, fileId))).data?.format?.bit_rate) || 0,
    { enabled: Boolean(fileId && !known), staleTime: Infinity, cacheTime: Infinity, retry: false },
  )
  return known || data || 0
}

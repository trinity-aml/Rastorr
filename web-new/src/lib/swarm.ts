import { useQuery } from '@tanstack/react-query'

import { post, urls } from './api'
import type { CacheState } from './types'

// The cache of a torrent, asked for every so many milliseconds; the next time only after the answer.
export const useCache = (hash: string, every: number) =>
  useQuery({
    queryKey: ['cache', hash],
    // the answer is null as long as the server knows nothing
    queryFn: async () => (await post<CacheState | null>(urls.cache(), { action: 'get', hash })) || {},
    refetchInterval: every,
    retry: false,
    gcTime: 0,
  }).data

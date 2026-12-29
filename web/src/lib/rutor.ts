import { useQuery } from '@tanstack/react-query'

import { get, urls } from './api'

// The state of the list of RuTor, which the server downloads and searches
export interface RutorStatus {
  enabled: boolean
  loading: boolean
  // 0 as long as nothing can be found
  torrents: number
  // false if only a part of it could be read
  complete: boolean
  updated: string | null
  error: string
}

export const RUTOR = ['rutor']
export const RUTOR_LIST = 'http://releases.yourok.ru/torr/rutor.ls'

export const useRutor = (isWanted: boolean) => {
  const { data, isLoading } = useQuery({
    queryKey: RUTOR,
    queryFn: ({ signal }) => get<RutorStatus>(urls.rutorStatus(), undefined, signal),
    enabled: isWanted,
    refetchInterval: ({ state: { data: status } }) => (status?.loading ? 2000 : status && !status.torrents && 15_000),
    retry: false,
  })
  return { rutor: isWanted ? data : undefined, isAsking: isLoading }
}

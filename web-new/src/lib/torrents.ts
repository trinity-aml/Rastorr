import { useQuery } from '@tanstack/react-query'

import i18n from '~/i18n'
import { toast } from '~/ui/toast'
import { post, urls } from './api'
import { rememberBitRates } from './bitRate'
import { rememberSpeeds } from './speedHistory'
import type { Settings, Torrent } from './types'

export const TORRENTS = ['torrents']

export const loadTorrents = async () => {
  const list = await post<Torrent[] | null>(urls.torrents(), { action: 'list' })
  return Array.isArray(list) ? list : []
}

export const getTorrent = (hash: string, signal?: AbortSignal) =>
  post<Torrent | undefined>(urls.torrents(), { action: 'get', hash }, { signal })

// The list, asked for every second. A torrent that did not change stays the same object.
export const useTorrents = () => {
  const { data, isError, isPending } = useQuery({
    queryKey: TORRENTS,
    queryFn: async () => {
      const list = await loadTorrents()
      rememberSpeeds(list)
      rememberBitRates(list)
      return list
    },
    refetchInterval: 1000,
    retry: 1,
  })
  return { torrents: data, isOffline: isError, isLoading: isPending }
}

export const useTorrent = (hash: string) => {
  const { torrents, ...state } = useTorrents()
  return { torrent: torrents?.find(torrent => torrent.hash === hash), ...state }
}

// `drop` stops a torrent and gives its cache free, `rem` deletes it. The list shows what became of it.
export const changeTorrents = async (action: 'drop' | 'rem', hashes: string[]) => {
  const answers = await Promise.allSettled(hashes.map(hash => post(urls.torrents(), { action, hash })))
  if (answers.some(({ status }) => status === 'rejected')) toast(i18n.t('ActionFailed'))
}

export const SETTINGS = ['settings']

export const loadSettings = () => post<Settings>(urls.settings(), { action: 'get' })

export const useSettings = () => useQuery({ queryKey: SETTINGS, queryFn: loadSettings, staleTime: 10_000 }).data

// What the server answers to `/echo`
export const useVersion = () =>
  useQuery({
    queryKey: ['version'],
    queryFn: async () => (await fetch(urls.echo())).text(),
    staleTime: Infinity,
  }).data || ''

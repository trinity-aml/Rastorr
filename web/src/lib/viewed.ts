import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'

import { post, urls } from './api'
import type { ViewedFile } from './types'

const CHANGED = 'rastorr-viewed-changed'
const NONE: ViewedFile[] = []

export const notifyViewedChanged = () => window.dispatchEvent(new Event(CHANGED))

const change = async (body: Record<string, unknown>) => {
  try {
    // it has to go on when the page is closed
    await post(urls.viewed(), body, { keepalive: true })
  } catch {
    // the list shows what the server knows
  }
  notifyViewedChanged()
}

// `timecode` is the position in seconds, 0 for a file that was watched to the end
export const setViewed = (hash: string, file: number, timecode = 0) =>
  change({ action: 'set', hash, file_index: file, timecode: Math.floor(timecode) })

export const removeViewed = (hash: string, file: number) => change({ action: 'rem', hash, file_index: file })
export const removeAllViewed = (hash: string) => removeViewed(hash, -1)

// The viewed files of all torrents. Other devices and programs change them as well.
export const useViewed = () => {
  const { data } = useQuery({
    queryKey: ['viewed'],
    queryFn: async ({ signal }) => {
      const list = await post<ViewedFile[] | null>(urls.viewed(), { action: 'list' }, { signal })
      return Array.isArray(list) ? list : NONE
    },
    refetchInterval: 60_000,
    refetchOnWindowFocus: 'always',
  })
  return data || NONE
}

// Once in the page: what is changed in one place is seen everywhere.
export const useViewedUpdates = () => {
  const queries = useQueryClient()
  useEffect(() => {
    const load = async () => {
      // the first list may be on its way, and what was changed is not in it
      await queries.cancelQueries({ queryKey: ['viewed'] })
      await queries.invalidateQueries({ queryKey: ['viewed'] })
    }
    window.addEventListener(CHANGED, load)
    return () => window.removeEventListener(CHANGED, load)
  }, [queries])
}

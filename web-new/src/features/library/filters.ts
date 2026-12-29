import { urls } from '~/lib/api'
import { ALL } from '~/lib/categories'
import type { Torrent } from '~/lib/types'
import { createStore } from '~/ui/store'

// What is written into the search field; it stays when a torrent is opened
export const query = createStore('')

// The hashes of what is selected, or null if nothing is to be selected
export const selection = createStore<string[] | null>(null)

interface Wanted {
  category: string
  query: string
  isByName: boolean
}

export const shownTorrents = (torrents: Torrent[], { category, query: text, isByName }: Wanted) => {
  const wanted = text.trim().toLowerCase()
  return torrents
    .filter(
      torrent =>
        (category === ALL || (torrent.category || '') === category) &&
        (!wanted || [torrent.title, torrent.name].some(name => (name || '').toLowerCase().includes(wanted))),
    )
    .sort(
      (a, b) =>
        (isByName
          ? (a.title || a.name || '').localeCompare(b.title || b.name || '')
          : (b.timestamp || 0) - (a.timestamp || 0)) || a.hash.localeCompare(b.hash),
    )
}

// The playlist of what the list shows
export const shownPlaylist = (category: string, text: string) => {
  const wanted = new URLSearchParams()
  if (category !== ALL) wanted.set('category', category || 'uncategorized')
  if (text.trim()) wanted.set('search', text.trim())
  const search = wanted.toString()
  return `${urls.playlistAll()}${search && `?${search}`}`
}

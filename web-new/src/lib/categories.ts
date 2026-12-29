import type { Torrent, Translate } from './types'

export const ALL = 'all'

export const CATEGORIES = [
  { id: 'movie', name: 'Movies' },
  { id: 'tv', name: 'Series' },
  { id: 'music', name: 'Music' },
  { id: 'other', name: 'Other' },
]

// Other programs write categories of their own.
export const categoryName = (id: string | undefined, t: Translate) => {
  if (!id) return t('Uncategorized')
  const known = CATEGORIES.find(category => category.id === id)
  return known ? t(known.name) : id.charAt(0).toUpperCase() + id.slice(1)
}

// The categories there are torrents of, with their number: ours first, then others, at last those without one.
export const countCategories = (torrents: Torrent[]) => {
  const counts = new Map<string, number>()
  torrents.forEach(({ category = '' }) => counts.set(category, (counts.get(category) || 0) + 1))
  const ours = CATEGORIES.map(({ id }) => id)
  const others = [...counts.keys()].filter(id => id && !ours.includes(id)).sort()
  return [...ours, ...others, ''].filter(id => counts.has(id)).map(id => ({ id, count: counts.get(id)! }))
}

import { get, urls } from './api'
import { parseSize } from './format'
import { hashOfSource } from './torrentSource'

export interface Found {
  Title: string
  Size?: string
  Hash?: string
  Magnet?: string
  Link?: string
  Tracker?: string
  Seed?: number
  Peer?: number
  Poster?: string
  Categories?: string
  CreateDate?: string
  trackers: string[]
}

type Answer = Omit<Found, 'trackers'> & { trackers?: string[] }

export type Source = 'all' | 'rutor' | 'jacred' | number
export interface Enabled {
  torznab: boolean
  rutor: boolean
  jacred: boolean
}

// What a tracker is asked for at once
export const PAGE = 100
// The numbers of Torznab
export const MOVIES = '2000'
export const SERIES = '5000'

// RuTor has nothing but films and series, by these names
const RUTOR_CATEGORIES: Record<string, RegExp> = { [MOVIES]: /movie/i, [SERIES]: /series|tvshow|anime/i }

export const hashOf = ({ Hash, Magnet }: Pick<Found, 'Hash' | 'Magnet'>) =>
  (Hash || hashOfSource(Magnet || '')).toLowerCase()

// One torrent is on several trackers: it is shown once, with the names of all, as the one that knows the most seeds
// describes it.
export const mergeResults = (lists: Answer[][]): Found[] => {
  const found = new Map<string, Found>()
  lists.flat().forEach(item => {
    const key = hashOf(item) || item.Link || `${item.Title} ${item.Size}`
    const known = found.get(key)
    const trackers = [...new Set([...(known?.trackers || []), ...(item.trackers || [item.Tracker || ''])])].filter(
      Boolean,
    )
    const best = known && (known.Seed || 0) >= (item.Seed || 0) ? known : item
    found.set(key, { ...best, Magnet: best.Magnet || known?.Magnet || item.Magnet, trackers })
  })
  return [...found.values()]
}

interface Query {
  query: string
  source: Source
  enabled: Enabled
  // only for Torznab: undefined for what is set for the tracker, '' for all
  category?: string
  offset?: number
  limit?: number
  signal?: AbortSignal
}

export interface Results {
  results: Found[]
  // names of what did not answer
  failed: string[]
  hasMore: boolean
}

// Throws if nothing answers
export const searchTorrents = async ({
  query,
  source,
  enabled,
  category,
  offset = 0,
  limit = PAGE,
  signal,
}: Query): Promise<Results> => {
  const ask = async (url: string, params?: Record<string, unknown>) =>
    (await get<Answer[] | null>(url, { query, ...params }, signal)) || []
  const all = (list: Answer[]) => ({ results: mergeResults([list]), failed: [], hasMore: false })

  if (source === 'rutor') return all(await ask(urls.rutorSearch()))
  if (source === 'jacred') return all(await ask(urls.jacredSearch()))
  if (source !== 'all') {
    const page = await ask(urls.torznabSearch(), { cat: category, index: source, offset, limit })
    return { ...all(page), hasMore: page.length >= limit }
  }

  const fits = ({ Categories: name }: Answer) => !category || !name || Boolean(RUTOR_CATEGORIES[category]?.test(name))
  const asked: [string, Promise<Answer[]>][] = []
  if (enabled.torznab) asked.push(['Torznab', ask(urls.torznabSearch(), { cat: category })])
  if (enabled.rutor) asked.push(['RuTor', ask(urls.rutorSearch()).then(list => list.filter(fits))])
  if (enabled.jacred) asked.push(['JacRed', ask(urls.jacredSearch())])

  const answers = await Promise.allSettled(asked.map(([, answer]) => answer))
  const errors = answers.flatMap(answer => (answer.status === 'rejected' ? [answer.reason] : []))
  if (errors.length && errors.length === asked.length) throw errors[0]
  return {
    results: mergeResults(answers.flatMap(answer => (answer.status === 'fulfilled' ? [answer.value] : []))),
    failed: asked.filter((_, index) => answers[index].status === 'rejected').map(([name]) => name),
    hasMore: false,
  }
}

export type Order = '' | 'seeds' | 'size' | 'peers'

// '' leaves them as the trackers have sent them
export const sortResults = (results: Found[], order: Order, isAscending: boolean) => {
  if (!order) return results
  const value = {
    seeds: (a: Found) => a.Seed || 0,
    peers: (a: Found) => a.Peer || 0,
    size: (a: Found) => parseSize(a.Size),
  }[order]
  return [...results].sort((a, b) => (isAscending ? value(a) - value(b) : value(b) - value(a)))
}

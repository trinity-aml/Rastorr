import axios from 'axios'

import { jacredSearchHost, searchHost, torznabSearchHost } from './Hosts'

export const EVERYWHERE = -1
// What a tracker is asked for at once
export const PAGE = 100
// The numbers of Torznab
export const MOVIES = '2000'
export const SERIES = '5000'

// RuTor has nothing but films and series, by these names
const RUTOR_CATEGORIES = { [MOVIES]: /movie/i, [SERIES]: /series|tvshow|anime/i }

export const hashOf = ({ Hash, Magnet }) => (Hash || Magnet?.match(/xt=urn:btih:([0-9a-z]+)/i)?.[1] || '').toLowerCase()

const sameTorrent = item => hashOf(item) || item.Link || `${item.Title} ${item.Size}`

// One torrent is on several trackers: it is shown once, with the names of all, as the one that knows
// the most seeds describes it.
export const mergeResults = lists => {
  const found = new Map()
  lists.flat().forEach(item => {
    const key = sameTorrent(item)
    const known = found.get(key)
    const trackers = [...new Set([...(known?.trackers || []), ...(item.trackers || [item.Tracker])])].filter(Boolean)
    const best = known && (known.Seed || 0) >= (item.Seed || 0) ? known : item
    found.set(key, { ...best, Magnet: best.Magnet || known?.Magnet || item.Magnet, trackers })
  })
  return [...found.values()]
}

const ask = async (url, params, signal) => {
  const { data } = await axios.get(url, { params, signal })
  return data || []
}

// `source` is EVERYWHERE, 'rutor', 'jacred' or the number of a Torznab tracker, `enabled` says which of
// `{ torznab, rutor, jacred }` there are. `category` is only for Torznab: undefined for what is set for
// the tracker, '' for all. Returns `{ results, failed }`, where `failed` are names, and throws if
// nothing answers.
export const searchTorrents = async ({ query, source, enabled, category, offset = 0, limit = PAGE, signal }) => {
  const torznab = parameters => ask(torznabSearchHost(), { query, cat: category, ...parameters }, signal)
  const rutor = () => ask(searchHost(), { query }, signal)
  const jacred = () => ask(jacredSearchHost(), { query }, signal)

  if (source === 'rutor') return { results: mergeResults([await rutor()]), failed: [] }
  if (source === 'jacred') return { results: mergeResults([await jacred()]), failed: [] }
  if (source !== EVERYWHERE) {
    const page = await torznab({ index: source, offset, limit })
    return { results: mergeResults([page]), failed: [], hasMore: page.length >= limit }
  }

  const fits = ({ Categories: name }) => !category || !name || Boolean(RUTOR_CATEGORIES[category]?.test(name))
  const sources = [
    enabled.torznab && ['Torznab', torznab()],
    enabled.rutor && ['RuTor', rutor().then(list => list.filter(fits))],
    enabled.jacred && ['JacRed', jacred()],
  ].filter(Boolean)
  const answers = await Promise.allSettled(sources.map(([, answer]) => answer))
  const errors = answers.filter(({ status }) => status === 'rejected')
  if (errors.length && errors.length === sources.length) throw errors[0].reason
  return {
    results: mergeResults(answers.filter(({ status }) => status === 'fulfilled').map(({ value }) => value)),
    failed: sources.filter((_, index) => answers[index].status === 'rejected').map(([name]) => name),
  }
}

import { get, urls } from './api'
import { parseTitle } from './titles'

export interface TmdbSettings {
  APIKey?: string
  APIURL?: string
  ImageURL?: string
  ImageURLRu?: string
}

let known: Promise<TmdbSettings> | undefined

// To be called when the settings change
export const forgetTmdb = () => {
  known = undefined
}

const load = () => {
  known ||= get<TmdbSettings>(urls.tmdb()).catch(() => {
    known = undefined
    return {}
  })
  return known
}

const address = (url: string | undefined, usual: string) => {
  const text = (url || usual).trim().replace(/\/$/, '')
  return /^https?:\/\//i.test(text) ? text : `https://${text.replace(/^\/\//, '')}`
}

const searchAddress = (url?: string) => {
  const base = address(url, 'https://api.themoviedb.org')
  if (base.includes('/3/search/multi')) return base
  return `${base.replace(/\/3.*$/, '').replace(/\/search.*$/, '')}/3/search/multi`
}

export const hasPosters = async () => Boolean((await load()).APIKey)

// Posters for a title from TMDB, none without a key for it
export const findPosters = async (title: string, language = 'en', signal?: AbortSignal) => {
  const { APIKey: key, APIURL: api, ImageURL: images, ImageURLRu: russian } = await load()
  if (!key || !title) return []
  const host = language === 'ru' ? address(russian, 'https://imagetmdb.com') : address(images, 'https://image.tmdb.org')
  try {
    const { results } = await get<{ results: { poster_path?: string }[] }>(
      searchAddress(api),
      { api_key: key, language, include_image_language: `${language},null,en`, query: title },
      signal,
    )
    return results.filter(({ poster_path: path }) => path).map(({ poster_path: path }) => `${host}/t/p/w300${path}`)
  } catch {
    return []
  }
}

const MOST_WORDS = 4
const LONGEST = 50

// The names of torrents are longer than what TMDB can be asked for.
export const shortTitle = (title = '') => {
  let base = title.trim()
  ;[' [', ' (', ' / '].forEach(end => {
    const place = base.indexOf(end)
    if (place > 0) base = base.slice(0, place).trim()
  })
  const parsed = parseTitle(base).title
  if (parsed && parsed.length <= LONGEST + 15) base = parsed
  const words = base.split(/\s+/).slice(0, MOST_WORDS).join(' ')
  if (words.length <= LONGEST) return words
  const cut = words.slice(0, LONGEST)
  return cut.slice(0, Math.max(cut.lastIndexOf(' '), 0)) || cut
}

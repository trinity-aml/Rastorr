import { filesOf, playableFiles } from './files'
import { askTmdb, pictureHost } from './tmdb'
import { parseTitle } from './titles'
import type { Torrent } from './types'

export interface Person {
  name: string
  role: string
  photo: string
}

// A film or a series as TMDB describes it
export interface Film {
  id: number
  isSeries: boolean
  title: string
  original: string
  overview: string
  backdrop: string
  poster: string
  // from 0 to 10, 0 if hardly anybody has voted
  rating: number
  genres: string[]
  date: string
  years: string
  minutes: number
  // from which age, as the country says it: 12+ or PG-13
  age: string
  seasons: number
  episodes: number
  // codes, such as DE
  countries: string[]
  language: string
  // of a series the channels
  studios: string[]
  // of a series those who had the idea
  directors: string[]
  writers: string[]
  cast: Person[]
  imdb: string
}

// What the search finds
export interface Found {
  id: number
  media_type: string
  title?: string
  name?: string
  original_title?: string
  original_name?: string
  release_date?: string
  first_air_date?: string
  poster_path?: string | null
}

export interface Wanted {
  names: string[]
  year?: number
  // known from the numbers of episodes
  isSeries: boolean
  category: string
  poster: string
}

const MOST_NAMES = 3
const FEW_VOTES = 10
const MOST_CAST = 20
const MOST_WRITERS = 3

// "Сезон: 1", "Серии 1-7 из 7", "2 сезон", "S01"
const ONLY_NUMBERS = /^(?:(?:сезон|сери[ия]|season|episodes?)[ы]?\s*:?\s*\d|\d[\d\s,-]*(?:й)?\s*(?:сезон|сери)|s\d+\b)/i

// A season without an episode, which the parser does not see
const HAS_SEASON =
  /(?:^|[^a-z0-9])s\d{1,2}(?:e\d|[^a-z0-9]|$)|(?:сезон|сери[ия]|season|episodes?)\s*:?\s*\d|\d\s*(?:-?й)?\s*(?:сезон|сери[ия])/i

// The names in one title: "Метрополис / Metropolis (Фриц Ланг / Fritz Lang) [1927, BDRip]". What is in brackets is
// none, and neither is what follows them.
const namesIn = (text = '') =>
  text
    .replace(/[([][^)\]]*[)\]]?/g, '(')
    .split(/\s*[/|]\s+|\s+[/|]\s*/)
    .map(part =>
      part
        .replace(/^[\s(]+/, '')
        .split('(')[0]
        .trim(),
    )
    .filter(part => part && !ONLY_NUMBERS.test(part))
    .map(part => (parseTitle(part).title || part).replace(/[\s.]+s\d{1,2}(?:e\d.*)?$/i, '').trim())
    .filter(Boolean)

// A film may have a year for a name: "2012 (2009)"
const yearIn = (text = '') =>
  Number(/[([](?:[^)\]]*[^\d)\]])?((?:19|20)\d\d)(?!\d)/.exec(text)?.[1]) || parseTitle(text).year

export const wantedFilm = (torrent: Torrent): Wanted | null => {
  const { title, name, category = '', poster = '' } = torrent
  const files = playableFiles(torrent)
  const isSound =
    files.length > 0 && files.every(({ path }) => /\.(?:mp3|flac|ape|m4a|ogg|opus|wav|wma|aac|dsf|dff)$/i.test(path))
  if (category === 'music' || isSound || (filesOf(torrent).length && !files.length)) return null
  const [own, original] = [parseTitle(title), parseTitle(name)]
  const names = [...namesIn(title), ...namesIn(name)]
  const isSeries =
    HAS_SEASON.test(`${title} ${name}`) ||
    [own, original, ...files.slice(0, 2).map(({ path }) => parseTitle(path.split('/').pop()))].some(
      ({ season, episode }) => Boolean(season || episode),
    )
  return names.length
    ? {
        names: [...new Set(names)].slice(0, MOST_NAMES),
        year: yearIn(title) || yearIn(name),
        isSeries,
        category,
        poster,
      }
    : null
}

// The same name is written in many ways.
const plain = (text = '') =>
  text
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/&/g, ' and ')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim()
    .replace(/^the /, '')

const yearOf = (date?: string) => Number((date || '').slice(0, 4)) || 0

// The film among those that were found, or undefined if none is sure to be it. Nothing is better than another film.
export const chooseFilm = (found: Found[], { names, year, isSeries, category, poster }: Wanted) => {
  const known = names.map(plain)
  const scores = found.map((film, index) => {
    if (!['movie', 'tv'].includes(film.media_type)) return 0
    const isTv = film.media_type === 'tv'
    if (film.poster_path && poster.endsWith(film.poster_path)) return 100
    if (isSeries && !isTv) return 0
    const own = yearOf(isTv ? film.first_air_date : film.release_date)
    const away = year && own ? year - own : 0
    // a later season has a later year
    if (isTv ? away < -1 : Math.abs(away) > 1) return 0
    const isSameYear = Boolean(year) && year === own
    const isSameName = [film.title, film.name, film.original_title, film.original_name].some(
      name => name && known.includes(plain(name)),
    )
    // TMDB knows more names than it tells
    if (!isSameName && !(isSameYear && index === 0)) return 0
    return (isSameName ? 10 : 1) + (isSameYear ? 4 : 0) + (category === (isTv ? 'tv' : 'movie') ? 2 : 0)
  })
  const best = Math.max(...scores, 0)
  return best ? found[scores.indexOf(best)] : undefined
}

interface Details {
  id: number
  title?: string
  name?: string
  original_title?: string
  original_name?: string
  original_language?: string
  overview?: string
  backdrop_path?: string | null
  poster_path?: string | null
  vote_average?: number
  vote_count?: number
  genres?: { name: string }[]
  release_date?: string
  first_air_date?: string
  last_air_date?: string
  in_production?: boolean
  runtime?: number | null
  episode_run_time?: number[]
  number_of_seasons?: number
  number_of_episodes?: number
  origin_country?: string[]
  production_countries?: { iso_3166_1: string }[]
  production_companies?: { name: string }[]
  networks?: { name: string }[]
  created_by?: { name: string }[]
  imdb_id?: string | null
  credits?: Credits
  aggregate_credits?: Credits
  release_dates?: { results?: { iso_3166_1: string; release_dates?: { certification?: string }[] }[] }
  content_ratings?: { results?: { iso_3166_1: string; rating?: string }[] }
}

interface Credits {
  cast?: { name: string; character?: string; roles?: { character?: string }[]; profile_path?: string | null }[]
  crew?: { name: string; job?: string }[]
}

// What TMDB calls our languages, and the country whose age limits people know there
const PLACES: Record<string, [language: string, country: string]> = {
  bg: ['bg-BG', 'BG'],
  en: ['en-US', 'US'],
  fr: ['fr-FR', 'FR'],
  ro: ['ro-RO', 'RO'],
  ru: ['ru-RU', 'RU'],
  ua: ['uk-UA', 'UA'],
  zh: ['zh-CN', 'CN'],
}

const ageIn = ({ release_dates: dates, content_ratings: ratings }: Details, country: string) => {
  const limits = [
    ...(ratings?.results || []).map(({ iso_3166_1: place, rating = '' }) => ({ place, limit: rating })),
    ...(dates?.results || []).map(({ iso_3166_1: place, release_dates: days = [] }) => ({
      place,
      limit: days.map(({ certification }) => certification).find(Boolean) || '',
    })),
  ].filter(({ limit }) => limit)
  return [country, 'US'].map(place => limits.find(known => known.place === place)?.limit).find(Boolean) || ''
}

const yearsOf = ({ first_air_date: first, last_air_date: last, in_production: goesOn }: Details) => {
  const [from, to] = [yearOf(first), yearOf(last)]
  if (!from) return ''
  if (goesOn) return `${from} –`
  return to > from ? `${from} – ${to}` : String(from)
}

export const describeFilm = (details: Details, isSeries: boolean, country: string, host: string): Film => {
  const picture = (path: string | null | undefined, width: string) => (path ? `${host}/t/p/${width}${path}` : '')
  const { cast = [], crew = [] } = details.aggregate_credits || details.credits || {}
  const withJob = (...jobs: string[]) => [
    ...new Set(crew.filter(({ job }) => jobs.includes(job || '')).map(({ name }) => name)),
  ]
  const namesOf = (list?: { name: string }[]) => (list || []).map(({ name }) => name)
  const date = (isSeries ? details.first_air_date : details.release_date) || ''
  return {
    id: details.id,
    isSeries,
    title: details.title || details.name || '',
    original: details.original_title || details.original_name || '',
    overview: details.overview || '',
    backdrop: picture(details.backdrop_path, 'w1280'),
    poster: picture(details.poster_path, 'w500'),
    rating: (details.vote_count || 0) >= FEW_VOTES ? details.vote_average || 0 : 0,
    genres: namesOf(details.genres),
    date,
    years: isSeries ? yearsOf(details) : String(yearOf(date) || ''),
    minutes: (isSeries ? details.episode_run_time?.[0] : details.runtime) || 0,
    age: ageIn(details, country),
    seasons: details.number_of_seasons || 0,
    episodes: details.number_of_episodes || 0,
    countries: details.production_countries?.length
      ? details.production_countries.map(({ iso_3166_1: code }) => code)
      : details.origin_country || [],
    language: details.original_language || '',
    studios: namesOf(isSeries && details.networks?.length ? details.networks : details.production_companies).slice(
      0,
      3,
    ),
    directors: isSeries ? namesOf(details.created_by) : withJob('Director'),
    writers: isSeries ? [] : withJob('Screenplay', 'Writer', 'Story').slice(0, MOST_WRITERS),
    cast: cast.slice(0, MOST_CAST).map(({ name, character, roles, profile_path: photo }) => ({
      name,
      role: character || roles?.map(role => role.character).find(Boolean) || '',
      photo: picture(photo, 'w185'),
    })),
    imdb: details.imdb_id || '',
  }
}

// What TMDB knows about the film of a torrent; null without a key, or if it is not sure which film it is
export const findFilm = async (wanted: Wanted, language: string, signal?: AbortSignal): Promise<Film | null> => {
  const [code, country] = PLACES[language] || PLACES.en
  for (const query of wanted.names) {
    const answer = await askTmdb<{ results?: Found[] }>('search/multi', { language: code, query }, signal)
    if (!answer) return null
    const film = chooseFilm(answer.results || [], wanted)
    if (!film) continue
    const isSeries = film.media_type === 'tv'
    const path = `${film.media_type}/${film.id}`
    const more = isSeries ? 'aggregate_credits,content_ratings' : 'credits,release_dates'
    const details = await askTmdb<Details>(path, { language: code, append_to_response: more }, signal)
    if (!details) return null
    // not everything is translated
    const inEnglish =
      details.overview || language === 'en' ? null : await askTmdb<Details>(path, { language: 'en-US' }, signal)
    const overview = details.overview || inEnglish?.overview
    return describeFilm({ ...details, overview }, isSeries, country, await pictureHost(language))
  }
  return null
}

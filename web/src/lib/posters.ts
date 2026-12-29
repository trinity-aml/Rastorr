import { parseTitle } from './titles'
import { askTmdb, pictureHost, tmdbSettings } from './tmdb'

export const hasPosters = async () => Boolean((await tmdbSettings()).APIKey)

// Posters for a title from TMDB, none without a key for it
export const findPosters = async (title: string, language = 'en', signal?: AbortSignal) => {
  if (!title) return []
  try {
    const answer = await askTmdb<{ results: { poster_path?: string }[] }>(
      'search/multi',
      { language, include_image_language: `${language},null,en`, query: title },
      signal,
    )
    const host = await pictureHost(language)
    return (answer?.results || [])
      .filter(({ poster_path: path }) => path)
      .map(({ poster_path: path }) => `${host}/t/p/w300${path}`)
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

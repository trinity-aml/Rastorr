import ptt from 'parse-torrent-title'

import type { Torrent } from './types'

const integer = { type: 'integer' }
ptt.addHandler('episode', /(\d{1,4})[- |. ]серия|серия[- |. ](\d{1,4})/i, integer)
ptt.addHandler('season', /sezon[- |. ](\d{1,3})|(\d{1,3})[- |. ]sezon/i, integer)
ptt.addHandler('season', /сезон[- |. ](\d{1,3})|(\d{1,3})[- |. ]сезон/i, integer)

export const parseTitle = (text?: string) => ptt.parse(text || '')

export const baseName = (path: string) => path.split('\\').pop()!.split('/').pop()!

// Without a bracket that is never closed and dots at the end
export const tidyTitle = (text = '') => {
  let tidy = text
  ;['()', '[]', '{}'].forEach(([left, right]) => {
    if (tidy.split(left).length !== tidy.split(right).length) tidy = tidy.split(left).slice(0, -1).join(left) || tidy
  })
  const isCut = /\.{3}$/.test(tidy)
  tidy = tidy.replace(/[\\.| ]+$/, '').trim()
  return isCut ? `${tidy}…` : tidy
}

// What a torrent is called on its card, with the year and the resolution if the names say them.
export const describeTitle = ({ title, name }: Pick<Torrent, 'title' | 'name'>) => {
  const [own, original] = [parseTitle(title), parseTitle(name)]
  const text = tidyTitle(own.title || original.title || title || name)
  return { text, year: own.year || original.year, resolution: own.resolution || original.resolution }
}

// S01E02, or '' if the name does not say it
export const episodeCode = (path: string) => {
  const { season, episode } = parseTitle(baseName(path))
  const code = (letter: string, value?: number) => (value ? `${letter}${String(value).padStart(2, '0')}` : '')
  return `${code('S', season)}${code('E', episode)}`
}

export const episodeLabel = (path: string, index: number) => {
  const name = baseName(path)
  const title = parseTitle(name).title || name.replace(/\.[^/.]+$/, '')
  const code = episodeCode(path)
  return code ? `${code} · ${title}` : `${index + 1}. ${title}`
}

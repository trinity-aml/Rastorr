import i18n from '~/i18n'
import type { Torrent } from './types'

const unit = (names: string[], index: number) => i18n.t(names[Math.min(index, names.length - 1)])

export const formatSize = (size?: number) => {
  if (!size || size < 1) return `0 ${i18n.t('B')}`
  const power = Math.min(Math.floor(Math.log(size) / Math.log(1024)), 4)
  const value = size / 1024 ** power
  return `${Number(value.toFixed(value < 10 ? 2 : value < 100 ? 1 : 0)).toLocaleString(numbers())} ${unit(['B', 'KB', 'MB', 'GB', 'TB'], power)}`
}

// Bytes per second as bits per second, like providers do
export const formatSpeed = (speed?: number) => formatBits((speed || 0) * 8)

export const formatBits = (bits: number) => {
  if (!bits || bits < 1) return `0 ${i18n.t('bps')}`
  const power = Math.min(Math.floor(Math.log(bits) / Math.log(1000)), 4)
  const value = bits / 1000 ** power
  return `${Number(value.toFixed(value < 10 && power > 1 ? 1 : 0)).toLocaleString(numbers())} ${unit(['bps', 'kbps', 'Mbps', 'Gbps', 'Tbps'], power)}`
}

// Browsers do not know our name for Ukrainian
const numbers = () => (i18n.language === 'ua' ? 'uk' : i18n.language || 'en')

export const formatPeers = (torrent?: Torrent | null) =>
  torrent?.active_peers
    ? `${torrent.active_peers} / ${torrent.total_peers ?? 0} · ${torrent.connected_seeders ?? 0}`
    : ''

export const formatDate = (value: string | number | Date) => {
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? '' : date.toLocaleDateString(numbers())
}

export const formatMoment = (value: string | number | Date) =>
  new Date(value).toLocaleString(numbers(), { dateStyle: 'short', timeStyle: 'short' })

export const formatNumber = (value: number) => value.toLocaleString(numbers())

// Browsers of older TVs show the codes.
const nameOf = (type: 'region' | 'language', code: string) => {
  try {
    return new Intl.DisplayNames([numbers()], { type }).of(code) || code
  } catch {
    return code
  }
}

export const countryName = (code: string) => nameOf('region', code)
export const languageName = (code: string) => nameOf('language', code)

// 7,5
export const formatRating = (value: number) =>
  value.toLocaleString(numbers(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })

// Bytes of a text like "1.5 GiB", "500 MB" or "1.5 GCiB", as trackers and the server write it
export const parseSize = (text?: string) => {
  const [, number, letter, suffix] = /^([\d.]+)\s*([KMGT]?)(i?B|CiB)$/i.exec((text || '').trim()) || []
  const value = parseFloat(number)
  if (Number.isNaN(value)) return 0
  const power = ['', 'K', 'M', 'G', 'T'].indexOf(letter.toUpperCase())
  return Math.round(value * (suffix.length > 1 ? 1024 : 1000) ** power)
}

const twoDigits = (value: number) => String(Math.floor(value)).padStart(2, '0')

// Seconds as HH:MM:SS
export const formatTime = (seconds: number) =>
  Number.isFinite(seconds) ? [seconds / 3600, (seconds % 3600) / 60, seconds % 60].map(twoDigits).join(':') : '00:00:00'

// The same without what is not needed: 1:02:03 or 2:03
export const shortTime = (seconds: number) => formatTime(seconds).replace(/^0(?:0:0?)?/, '')

import type { Translate } from './types'

export type Probed = Record<string, unknown>

// The fields of a probe begin with capital letters, but not in all versions of the server
const field = (track: Probed, name: string) => track?.[name] ?? track?.[name[0].toLowerCase() + name.slice(1)]

export const audioTracksOf = (probe?: Record<string, unknown> | null) =>
  ((probe?.Tracks || probe?.tracks || []) as Probed[]).filter(
    track => String(field(track, 'Type')).toLowerCase() === 'audio',
  )

// The number of a track for the server; `ordinal` is its place in the list
export const audioTrackNumber = (track: Probed, ordinal: number) => {
  const number = Number(field(track, 'Index'))
  return Number.isInteger(number) && number >= 0 ? number : ordinal
}

// The first that fits: "eac3" has "ac3" in it as well
const CODECS: [RegExp, string][] = [
  [/eac3|e-ac-?3/, 'E-AC3'],
  [/true-?hd|mlp/, 'TrueHD'],
  [/ac-?3|a\/52/, 'AC3'],
  [/dts/, 'DTS'],
  [/aac|mpegversion=(\(int\))?4/, 'AAC'],
  [/opus/, 'Opus'],
  [/vorbis/, 'Vorbis'],
  [/flac/, 'FLAC'],
  [/mp3|layer=\(int\)3/, 'MP3'],
  [/pcm|audio\/x-raw/, 'PCM'],
]

const codecName = (track: Probed) => {
  const codec = String(field(track, 'Codec') || '')
  const caps = String(field(track, 'CapsName') || '')
  const text = `${caps} ${codec}`.toLowerCase()
  const known = CODECS.find(([pattern]) => pattern.test(text))
  if (known) return known[1]
  return (caps || codec)
    .split(',')[0]
    .trim()
    .replace(/^audio\/(?:x-)?/i, '')
    .replace(/[_-]+/g, ' ')
    .toUpperCase()
}

export const audioTrackLabel = (track: Probed, ordinal: number, t: Translate) => {
  const title = String(field(track, 'Title') || '').trim()
  const language = String(field(track, 'Language') || '')
    .trim()
    .toUpperCase()
  const channels = Number(field(track, 'Channels'))
  const rate = Number(field(track, 'Rate'))
  return {
    name: title || language || `${t('GStreamer.AudioTrack')} ${ordinal + 1}`,
    details: [
      title && language,
      codecName(track),
      channels > 0 && `${channels} ch`,
      rate > 0 && `${Math.round(rate / 1000)} kHz`,
    ]
      .filter(Boolean)
      .join(' · '),
  }
}

// The fields of a probe begin with capital letters, but not in all versions of the server
const field = (track, name) => track?.[name] ?? track?.[`${name[0].toLowerCase()}${name.slice(1)}`]

export const audioTracksOf = probe =>
  (probe?.Tracks || probe?.tracks || []).filter(track => String(field(track, 'Type')).toLowerCase() === 'audio')

// The number of a track for the server; `ordinal` is its place in the list.
export const audioTrackNumber = (track, ordinal) => {
  const number = Number(field(track, 'Index'))
  return Number.isInteger(number) && number >= 0 ? number : ordinal
}

const audioCodecName = track => {
  const codec = String(field(track, 'Codec') || '')
  const caps = String(field(track, 'CapsName') || '')
  const value = `${caps} ${codec}`.toLowerCase()

  switch (true) {
    case value.includes('eac3') || value.includes('e-ac3') || value.includes('e-ac-3'):
      return 'E-AC3'
    case value.includes('truehd') || value.includes('true-hd') || value.includes('mlp'):
      return 'TrueHD'
    case value.includes('ac3') || value.includes('ac-3') || value.includes('a/52'):
      return 'AC3'
    case value.includes('dts'):
      return 'DTS'
    case value.includes('aac') || value.includes('mpegversion=(int)4') || value.includes('mpegversion=4'):
      return 'AAC'
    case value.includes('opus'):
      return 'Opus'
    case value.includes('vorbis'):
      return 'Vorbis'
    case value.includes('flac'):
      return 'FLAC'
    case value.includes('mp3') || value.includes('layer=(int)3'):
      return 'MP3'
    case value.includes('pcm') || value.includes('audio/x-raw'):
      return 'PCM'
    default: {
      const shortName = (caps || codec).split(',')[0].trim()
      return shortName
        .replace(/^audio\/(?:x-)?/i, '')
        .replace(/[_-]+/g, ' ')
        .toUpperCase()
    }
  }
}

export const audioTrackLabel = (track, ordinal, t) => {
  const title = String(field(track, 'Title') || '').trim()
  const language = String(field(track, 'Language') || '').trim()
  const channels = Number(field(track, 'Channels'))
  const rate = Number(field(track, 'Rate'))
  const details = [
    title && language ? language.toUpperCase() : '',
    audioCodecName(track),
    channels > 0 ? `${channels} ch` : '',
    rate > 0 ? `${Math.round(rate / 1000)} kHz` : '',
  ].filter(Boolean)
  return {
    primary: title || language.toUpperCase() || `${t('GStreamer.AudioTrack')} ${ordinal + 1}`,
    secondary: details.join(' / '),
  }
}

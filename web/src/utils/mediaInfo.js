import { humanizeSize } from './Utils'
import { formatTime } from './time'

// Codecs by the names of ffprobe, where these are not what people know
const CODECS = {
  h264: 'H.264',
  hevc: 'H.265 (HEVC)',
  mpeg4: 'MPEG-4',
  mpeg2video: 'MPEG-2',
  eac3: 'E-AC3',
  truehd: 'TrueHD',
  opus: 'Opus',
  vorbis: 'Vorbis',
  subrip: 'SRT',
  hdmv_pgs_subtitle: 'PGS',
  dvd_subtitle: 'VobSub',
  mov_text: 'MP4 text',
  webvtt: 'WebVTT',
}

const codecName = ({ codec_name: name = '', profile = '' }) => {
  // the profile is the real name there: DTS-HD MA
  if (name === 'dts' && profile) return profile
  return CODECS[name] || name.replace(/_/g, ' ').toUpperCase()
}

const bitRate = value => {
  const kilobits = Number(value) / 1000
  if (!kilobits) return ''
  return kilobits >= 1000 ? `${(kilobits / 1000).toFixed(1)} Mb/s` : `${Math.round(kilobits)} kb/s`
}

const frameRate = (value = '') => {
  const [frames, seconds = 1] = value.split('/').map(Number)
  const rate = frames / seconds
  return rate > 0 && Number.isFinite(rate) ? `${Number(rate.toFixed(3))} fps` : ''
}

const dynamicRange = ({ color_transfer: transfer, side_data_list: sideData }) => {
  const dolby = (sideData || []).find(data => data.dv_profile !== undefined)
  const range = { smpte2084: 'HDR10', 'arib-std-b67': 'HLG' }[transfer]
  return [dolby && `Dolby Vision ${dolby.dv_profile}`, range].filter(Boolean).join(' / ')
}

const bitDepth = ({ pix_fmt: format = '' }) => {
  const [, depth] = format.match(/p0?(10|12)(?:le|be)?$/) || []
  return depth ? `${depth} bit` : ''
}

const channels = ({ channel_layout: layout = '', channels: count }) =>
  layout.replace(/\(.*\)/, '') || (count ? `${count} ch` : '')

// Programs write the names of tags as they like
const tagOf = ({ tags }, name) => Object.entries(tags || {}).find(([key]) => key.toLowerCase() === name)?.[1] || ''

// Tags of Matroska have such a one for each track
const trackBitRate = stream => bitRate(stream.bit_rate) || bitRate(tagOf(stream, 'bps') || tagOf(stream, 'bps-eng'))

const join = parts => parts.filter(Boolean).join(', ')

// What ffprobe says about a file, for people: `{ file, video, audio, subtitles }`, where the first is
// a list of texts and the others are lists of `{ name, details, isDefault, isForced }`.
export const describeMedia = ({ format, streams }) => {
  const tracks = (type, details) =>
    (streams || [])
      // covers are pictures, though they count as video
      .filter(stream => stream.codec_type === type && !stream.disposition?.attached_pic)
      .map(stream => {
        const language = tagOf(stream, 'language').replace(/^und$/, '').toUpperCase()
        return {
          name: [language, tagOf(stream, 'title')].filter(Boolean).join(' · '),
          details: join([codecName(stream), ...details(stream)]),
          isDefault: Boolean(stream.disposition?.default),
          isForced: Boolean(stream.disposition?.forced),
        }
      })

  return {
    file: [
      format?.format_long_name || format?.format_name,
      Number(format?.duration) > 0 && formatTime(Number(format.duration)),
      Number(format?.size) > 0 && humanizeSize(Number(format.size)),
      bitRate(format?.bit_rate),
    ].filter(Boolean),
    video: tracks('video', stream => [
      stream.width && stream.height && `${stream.width}×${stream.height}`,
      frameRate(stream.avg_frame_rate),
      dynamicRange(stream),
      bitDepth(stream),
      trackBitRate(stream),
    ]),
    audio: tracks('audio', stream => [
      channels(stream),
      Number(stream.sample_rate) > 0 && `${Number(stream.sample_rate) / 1000} kHz`,
      trackBitRate(stream),
    ]),
    subtitles: tracks('subtitle', () => []),
  }
}

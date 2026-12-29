import { formatSize, formatTime } from './format'

interface Stream {
  codec_type?: string
  codec_name?: string
  profile?: string
  width?: number
  height?: number
  avg_frame_rate?: string
  color_transfer?: string
  pix_fmt?: string
  channel_layout?: string
  channels?: number
  sample_rate?: string
  bit_rate?: string
  tags?: Record<string, string>
  disposition?: Record<string, number>
  side_data_list?: { dv_profile?: number }[]
}

export interface Probe {
  format?: {
    format_name?: string
    format_long_name?: string
    duration?: string
    size?: string
    bit_rate?: string
  }
  streams?: Stream[]
}

export interface Track {
  name: string
  details: string
  isDefault: boolean
  isForced: boolean
}

// Codecs by the names of ffprobe, where these are not what people know
const CODECS: Record<string, string> = {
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

const codecName = ({ codec_name: name = '', profile = '' }: Stream) =>
  // the profile is the real name there: DTS-HD MA
  name === 'dts' && profile ? profile : CODECS[name] || name.replace(/_/g, ' ').toUpperCase()

const bitRate = (value?: string) => {
  const kilobits = Number(value) / 1000
  if (!kilobits) return ''
  return kilobits >= 1000 ? `${(kilobits / 1000).toFixed(1)} Mb/s` : `${Math.round(kilobits)} kb/s`
}

const frameRate = (value = '') => {
  const [frames, seconds = 1] = value.split('/').map(Number)
  const rate = frames / seconds
  return rate > 0 && Number.isFinite(rate) ? `${Number(rate.toFixed(3))} fps` : ''
}

const dynamicRange = ({ color_transfer: transfer = '', side_data_list: sideData }: Stream) => {
  const dolby = (sideData || []).find(data => data.dv_profile !== undefined)
  const range = ({ smpte2084: 'HDR10', 'arib-std-b67': 'HLG' } as Record<string, string>)[transfer]
  return [dolby && `Dolby Vision ${dolby.dv_profile}`, range].filter(Boolean).join(' / ')
}

const bitDepth = ({ pix_fmt: format = '' }: Stream) => {
  const depth = /p0?(10|12)(?:le|be)?$/.exec(format)?.[1]
  return depth ? `${depth} bit` : ''
}

const channels = ({ channel_layout: layout = '', channels: count }: Stream) =>
  layout.replace(/\(.*\)/, '') || (count ? `${count} ch` : '')

// Programs write the names of tags as they like
const tagOf = ({ tags }: Stream, name: string) =>
  Object.entries(tags || {}).find(([key]) => key.toLowerCase() === name)?.[1] || ''

// Tags of Matroska have such a one for each track
const trackBitRate = (stream: Stream) =>
  bitRate(stream.bit_rate) || bitRate(tagOf(stream, 'bps') || tagOf(stream, 'bps-eng'))

// What ffprobe says about a file, for people
export const describeMedia = ({ format, streams }: Probe) => {
  const tracks = (type: string, details: (stream: Stream) => (string | false | 0 | undefined)[]): Track[] =>
    (streams || [])
      // covers are pictures, though they count as video
      .filter(stream => stream.codec_type === type && !stream.disposition?.attached_pic)
      .map(stream => ({
        name: [tagOf(stream, 'language').replace(/^und$/, '').toUpperCase(), tagOf(stream, 'title')]
          .filter(Boolean)
          .join(' · '),
        details: [codecName(stream), ...details(stream)].filter(Boolean).join(', '),
        isDefault: Boolean(stream.disposition?.default),
        isForced: Boolean(stream.disposition?.forced),
      }))

  return {
    file: [
      format?.format_long_name || format?.format_name,
      Number(format?.duration) > 0 && formatTime(Number(format?.duration)),
      Number(format?.size) > 0 && formatSize(Number(format?.size)),
      bitRate(format?.bit_rate),
    ].filter(Boolean) as string[],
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

import i18n from '~/i18n'
import { formatBits, formatSize, formatSpeed, formatTime, parseSize, shortTime } from './format'
import { describeMedia } from './mediaInfo'

beforeAll(() => void i18n.changeLanguage('en'))

test('a film is described in the words of people', () => {
  const info = describeMedia({
    format: {
      format_name: 'matroska,webm',
      format_long_name: 'Matroska / WebM',
      duration: '5025.5',
      size: '9437184',
      bit_rate: '15234000',
    },
    streams: [
      {
        codec_type: 'video',
        codec_name: 'hevc',
        width: 3840,
        height: 2160,
        avg_frame_rate: '24000/1001',
        pix_fmt: 'yuv420p10le',
        color_transfer: 'smpte2084',
        side_data_list: [{}, { dv_profile: 8 }],
        disposition: { default: 1 },
      },
      { codec_type: 'video', codec_name: 'mjpeg', width: 600, height: 800, disposition: { attached_pic: 1 } },
      {
        codec_type: 'audio',
        codec_name: 'eac3',
        channels: 6,
        channel_layout: '5.1(side)',
        sample_rate: '48000',
        bit_rate: '640000',
        disposition: { default: 1 },
        tags: { language: 'rus', TITLE: 'Дубляж' },
      },
      {
        codec_type: 'audio',
        codec_name: 'dts',
        profile: 'DTS-HD MA',
        channels: 8,
        tags: { language: 'und', BPS: '4100000' },
      },
      { codec_type: 'subtitle', codec_name: 'subrip', disposition: { forced: 1 }, tags: { language: 'eng' } },
      { codec_type: 'attachment', codec_name: 'ttf' },
    ],
  })
  expect(info.file).toEqual(['Matroska / WebM', '01:23:45', '9 MB', '15.2 Mb/s'])
  expect(info.video).toEqual([
    {
      name: '',
      details: 'H.265 (HEVC), 3840×2160, 23.976 fps, Dolby Vision 8 / HDR10, 10 bit',
      isDefault: true,
      isForced: false,
    },
  ])
  expect(info.audio.map(({ name, details }) => [name, details])).toEqual([
    ['RUS · Дубляж', 'E-AC3, 5.1, 48 kHz, 640 kb/s'],
    ['', 'DTS-HD MA, 8 ch, 4.1 Mb/s'],
  ])
  expect(info.subtitles).toEqual([{ name: 'ENG', details: 'SRT', isDefault: false, isForced: true }])
})

test('what is not known is left out', () => {
  const nothing = { file: [], video: [], audio: [], subtitles: [] }
  expect(describeMedia({})).toEqual(nothing)
  expect(describeMedia({ streams: [], format: { duration: '0', size: '', bit_rate: '' } })).toEqual(nothing)
  const [video] = describeMedia({ streams: [{ codec_type: 'video', codec_name: 'vp9', avg_frame_rate: '0/0' }] }).video
  expect(video.details).toBe('VP9')
})

test('times', () => {
  expect([formatTime(5025.9), formatTime(NaN)]).toEqual(['01:23:45', '00:00:00'])
  expect([5025, 36000, 605, 65, 5].map(shortTime)).toEqual(['1:23:45', '10:00:00', '10:05', '1:05', '0:05'])
})

test('sizes and speeds', () => {
  expect([undefined, 512, 1536, 1.5 * 1024 ** 3, 47.13 * 1024 ** 3].map(formatSize)).toEqual([
    '0 B',
    '512 B',
    '1.5 KB',
    '1.5 GB',
    '47.1 GB',
  ])
  expect([formatSpeed(0), formatSpeed(1e6), formatSpeed(1.55e7), formatBits(8.4e6)]).toEqual([
    '0 bps',
    '8 Mbps',
    '124 Mbps',
    '8.4 Mbps',
  ])
  expect(['1.5 GiB', '1.5 GCiB', '500 MB', '7 kb', '1024 B', '12', '', undefined].map(parseSize)).toEqual([
    1610612736, 1610612736, 500000000, 7000, 1024, 0, 0, 0,
  ])
})

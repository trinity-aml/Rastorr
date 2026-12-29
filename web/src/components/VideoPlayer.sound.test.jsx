import Hls from 'hls.js'
import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'
import { readWatchHistory } from 'utils/watchHistory'

import VideoPlayer from './VideoPlayer'

jest.mock('hls.js', () => {
  class FakeHls {
    static made = []

    static isSupported = () => true

    static Events = { MANIFEST_PARSED: 'parsed', SUBTITLE_TRACKS_UPDATED: 'subtitles', ERROR: 'error' }

    static ErrorTypes = { NETWORK_ERROR: 'network', MEDIA_ERROR: 'media' }

    constructor(config) {
      this.config = config
      this.handlers = {}
      FakeHls.made.push(this)
    }

    on(event, handler) {
      this.handlers[event] = handler
    }

    emit(event, data) {
      this.handlers[event](event, data)
    }

    loadSource(source) {
      this.source = source
    }

    // eslint-disable-next-line class-methods-use-this
    attachMedia = () => {}

    // eslint-disable-next-line class-methods-use-this
    stopLoad = () => {}

    destroy() {
      this.isDestroyed = true
    }
  }
  return FakeHls
})
jest.mock('react-i18next', () => ({
  ...jest.requireActual('react-i18next'),
  useTranslation: () => ({ t: key => key }),
}))
jest.mock('utils/MediaBase', () => ({ ...jest.requireActual('utils/MediaBase'), useExternalMediaBase: () => null }))
jest.mock('utils/Utils', () => ({
  humanizeSize: size => (size ? `${size} B` : ''),
  humanizeSpeed: speed => (speed ? `${speed} bps` : ''),
  getPeerString: ({ active_peers: active }) => active && `${active} peers`,
}))

let container
let onNotSupported
const tracks = [
  { Type: 'video', Index: 0 },
  { Type: 'audio', Index: 0, Language: 'ru', CapsName: 'audio/x-ac3' },
  { Type: 'audio', Index: 1, Language: 'en', CapsName: 'audio/x-ac3' },
]
const swarm = { Torrent: { download_speed: 5, active_peers: 3 }, Filled: 7, Capacity: 9 }

const render = async props => {
  await act(async () => {
    mountComponent(
      <VideoPlayer
        hash='ab'
        fileId={4}
        videoSrc='/gst/ab/master.m3u8?index=4&audio=-1'
        downloadSrc='/stream/film.mkv'
        onNotSupported={onNotSupported}
        hls
        initiallyOpen
        showTrigger={false}
        {...props}
      />,
      container,
    )
  })
}
const player = () => Hls.made[Hls.made.length - 1]
const video = () => document.querySelector('video')
const begin = served =>
  act(async () => {
    player().emit('parsed', { levels: [{ url: [`http://host/gst/ab.sid/video.m3u8?audio=${served}`] }] })
    Object.defineProperty(video(), 'readyState', { configurable: true, value: 4 })
    Simulate.loadedMetadata(video())
  })
const soundButton = () => document.querySelector('button[aria-label="GStreamer.AudioTrack"]')
const sounds = () => Array.from(document.querySelectorAll('[role="menuitem"]'))

beforeEach(() => {
  localStorage.clear()
  Hls.made.length = 0
  onNotSupported = jest.fn()
  jest.spyOn(HTMLMediaElement.prototype, 'play').mockResolvedValue()
  jest.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {})
  jest.spyOn(HTMLMediaElement.prototype, 'load').mockImplementation(() => {})
  global.fetch = jest.fn(url => {
    const answer = url.includes('/probe') ? { Tracks: tracks } : url.endsWith('/cache') ? swarm : {}
    return Promise.resolve({ ok: true, json: () => Promise.resolve(answer) })
  })
  container = document.createElement('div')
  document.body.appendChild(container)
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
  jest.restoreAllMocks()
  delete global.fetch
})

test('the sound can be changed while a film is playing, and is remembered', async () => {
  await render()
  expect(player().source).toContain('audio=-1')
  expect(soundButton()).toBeNull()
  await begin(1)
  act(() => Simulate.click(soundButton()))
  expect(sounds().map(item => item.textContent)).toEqual(['RUAC3', 'ENAC3'])
  // the one that the server has chosen
  expect(sounds().map(item => item.className.includes('Mui-selected'))).toEqual([false, true])

  const first = player()
  video().currentTime = 754
  await act(async () => Simulate.click(sounds()[0]))
  expect(first.isDestroyed).toBe(true)
  expect(player().source).toMatch(/index=4&audio=0/)
  expect(player().config.startPosition).toBe(754)
  expect(readWatchHistory().ab).toMatchObject({ file: 4, audio: 0 })
  await begin(0)
  expect(video().currentTime).toBe(754)

  // the next episode
  await render({ fileId: 5, key: 'other', videoSrc: '/gst/ab/master.m3u8?index=5&audio=-1' })
  expect(player().source).toMatch(/index=5&audio=0/)
  expect(player().config.startPosition).toBe(-1)
  expect(readWatchHistory().ab).toMatchObject({ file: 5, audio: 0 })
})

test('the player shows how the download goes', async () => {
  await render()
  expect(document.body.textContent).toContain('↓ 5 bps  ·  Peers: 3 peers  ·  Cache: 7 B / 9 B')
})

test('a film that cannot be played leaves a link', async () => {
  await render()
  await act(async () => player().emit('error', { fatal: true, type: 'other' }))
  const alert = document.querySelector('[role="alert"]')
  expect(alert.textContent).toContain('PlaybackFailed')
  expect(alert.querySelector('a').getAttribute('href')).toBe('/stream/film.mkv')
})

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import { playing } from '~/features/play/play'
import type { TorrentFile } from '~/lib/types'
import { actions, FILM, pretendToPlay, SERIES, show, t, usualServer } from '~/test/tools'
import { Player } from './Player'
import { useCast } from './useCast'

vi.mock('./useCast', () => ({ useCast: vi.fn() }))

const hls = vi.hoisted(() => ({ made: [] as Record<string, unknown>[] }))
vi.mock('hls.js', () => ({
  default: class {
    static isSupported = () => true
    static Events = new Proxy({}, { get: (_, name) => name })
    static ErrorTypes = { MEDIA_ERROR: 'media', NETWORK_ERROR: 'network' }
    listeners: Record<string, (event: string, data: object) => void> = {}
    source = ''
    options: object
    subtitleTrack = -1
    subtitleDisplay = true
    isGone = false
    constructor(options: object) {
      this.options = options
      hls.made.push(this as unknown as Record<string, unknown>)
    }
    on(name: string, listener: () => void) {
      this.listeners[name] = listener
    }
    loadSource(source: string) {
      this.source = source
    }
    attachMedia() {}
    detachMedia() {}
    get config() {
      return this.options
    }
    startLoad() {}
    stopLoad() {}
    recoverMediaError() {}
    destroy() {
      this.isGone = true
    }
  },
}))
interface FakeHls {
  source: string
  options: { startPosition: number }
  subtitleTrack: number
  isGone: boolean
  listeners: Record<string, (event: string, data: object) => void>
}
const lastHls = () => hls.made[hls.made.length - 1] as unknown as FakeHls

const cast = {
  isReady: false,
  isAvailable: false,
  isBusy: false,
  isConnected: false,
  error: 'HTTPS' as const,
  isPaused: false,
  time: 0,
  duration: 0,
  canPause: true,
  canSeek: true,
  start: vi.fn(async () => {}),
  toggle: vi.fn(),
  seek: vi.fn(),
  disconnect: vi.fn(),
}

const mp4: TorrentFile = { id: 1, path: 'Metropolis.mp4', length: 1 }
const mkv: TorrentFile = { id: 1, path: 'Metropolis.mkv', length: 1 }
const probe = `/gst/${FILM.hash}/probe`
const KEPT = { TrackTimecode: true }

let media: ReturnType<typeof pretendToPlay>
beforeEach(() => {
  media = pretendToPlay()
  hls.made.length = 0
  vi.mocked(useCast).mockReturnValue(cast)
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
  playing.set(null)
})

const open = async (file = mp4, torrent = FILM, others: object = {}) => {
  const onClose = vi.fn()
  const view = show(<Player film={{ torrent, file, ...others }} onClose={onClose} />)
  await act(async () => {})
  const video = document.querySelector('video')!
  return { ...view, onClose, video }
}
// What a browser tells when it knows the beginning of a film
const begin = async (video: HTMLVideoElement, duration = 3600) => {
  Object.defineProperty(video, 'readyState', { configurable: true, value: 1 })
  Object.defineProperty(video, 'duration', { configurable: true, value: duration })
  await act(async () => {
    fireEvent(video, new Event('durationchange'))
    fireEvent(video, new Event('loadedmetadata'))
    await video.play()
  })
}
const press = (key: string, others = {}) => fireEvent.keyDown(screen.getByRole('dialog'), { key, ...others })

test('plays a file as it is, with its name, and lets go of it in the end', async () => {
  usualServer()
  const { video, unmount } = await open(SERIES.file_stats![1], SERIES)
  expect(video.src).toMatch(/\/stream\/Pioneer\.One\.S01E02\.mp4\?link=a+&index=2&play$/)
  expect(screen.getByRole('heading').textContent).toBe('Pioneer One · S01E02')
  expect(screen.getByRole('status', { name: t('Loading') })).toBeTruthy()
  await begin(video)
  expect(screen.queryByRole('status', { name: t('Loading') })).toBeNull()
  expect(screen.getByText('/ 1:00:00')).toBeTruthy()
  expect(JSON.parse(localStorage.getItem('watchHistory')!)[SERIES.hash]).toMatchObject({ file: 2, duration: 3600 })
  unmount()
  expect(video.getAttribute('src')).toBeNull()
})

test('the buttons and the keys: play, jump, mute, speed', async () => {
  usualServer()
  const { video, onClose } = await open()
  await begin(video)
  await userEvent.click(screen.getByRole('button', { name: t('Pause') }))
  expect(media.pause).toHaveBeenCalled()
  press(' ')
  expect(screen.getByRole('button', { name: t('Pause') })).toBeTruthy()
  // two presses are one jump
  press('ArrowRight')
  press('ArrowRight')
  expect(video.currentTime).toBe(0)
  await waitFor(() => expect(video.currentTime).toBe(20))
  // a remote control only says a number
  press('Unidentified', { keyCode: 412 })
  await waitFor(() => expect(video.currentTime).toBe(10))
  press('m')
  expect(video.muted).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: t('Unmute') }))
  expect(video.muted).toBe(false)
  fireEvent.change(screen.getByRole('slider', { name: t('Volume') }), { target: { value: '40' } })
  expect(video.volume).toBe(0.4)
  await userEvent.click(screen.getByRole('button', { name: t('PlaybackSpeed') }))
  await userEvent.click(screen.getByRole('menuitemradio', { name: '1.5×' }))
  expect(video.playbackRate).toBe(1.5)
  press('Escape')
  expect(onClose).toHaveBeenCalled()
})

test('the sound comes back after the slider was at its end', async () => {
  usualServer()
  const { video } = await open()
  const slider = screen.getByRole<HTMLInputElement>('slider', { name: t('Volume') })
  fireEvent.change(slider, { target: { value: '40' } })
  fireEvent.change(slider, { target: { value: '0' } })
  expect(video.muted).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: t('Unmute') }))
  expect([video.muted, video.volume, slider.value]).toEqual([false, 0.4, '40'])
})

test('the line shows the place and what is loaded; it jumps when it is let go', async () => {
  usualServer()
  const { video } = await open()
  await begin(video, 100)
  const line = screen.getByRole<HTMLInputElement>('slider', { name: t('Position') })
  video.currentTime = 10
  Object.defineProperty(video, 'buffered', { value: { length: 1, start: () => 0, end: () => 50 } })
  fireEvent(video, new Event('timeupdate'))
  fireEvent(video, new Event('progress'))
  expect(line.style.getPropertyValue('--seen')).toBe('10%')
  expect(line.style.getPropertyValue('--loaded')).toBe('50%')
  fireEvent.change(line, { target: { value: '70' } })
  expect(video.currentTime).toBe(10)
  fireEvent.pointerUp(line)
  expect(video.currentTime).toBe(70)
})

test('the controls hide while a film plays and nobody touches anything', async () => {
  usualServer()
  vi.useFakeTimers()
  const { video } = await open()
  await begin(video)
  const box = screen.getByRole('dialog')
  expect(box.className).not.toContain('player-quiet')
  act(() => void vi.advanceTimersByTime(3500))
  expect(box.className).toContain('player-quiet')
  fireEvent.pointerMove(box, { clientX: 5, clientY: 5 })
  expect(box.className).not.toContain('player-quiet')
  act(() => video.pause())
  act(() => void vi.advanceTimersByTime(3500))
  expect(box.className).not.toContain('player-quiet')
})

test('goes on where it was left once its length is known, and starts anew after the credits', async () => {
  const requests = usualServer({ '/settings': KEPT, '/viewed': [{ hash: FILM.hash, file_index: 1, timecode: 40 }] })
  const first = await open()
  expect(first.video.currentTime).toBe(0)
  await begin(first.video, 100)
  expect(first.video.currentTime).toBe(40)
  // it tells the server the place in the end
  first.video.currentTime = 60
  fireEvent(first.video, new Event('timeupdate'))
  first.unmount()
  expect(actions(requests, '/viewed')).toEqual([{ action: 'set', hash: FILM.hash, file_index: 1, timecode: 60 }])

  const second = await open()
  await begin(second.video, 41)
  expect(second.video.currentTime).toBe(0)
})

test('has the subtitle files next to it, and remembers that none are wanted', async () => {
  usualServer({
    [`/subs/${FILM.hash}/1`]: [
      { url: '/subs/ab/2?track=4', lang: 'en', name: 'film.en.srt', title: 'film.en' },
      { url: '/subs/ab/2?track=5', lang: 'und', name: 'film.srt', title: 'film' },
    ],
  })
  const { video, unmount } = await open()
  const shown = () =>
    [...video.querySelectorAll('track')].map(({ src, label }) => [src.replace(/^.*\/subs/, ''), label])
  await waitFor(() => expect(shown()).toEqual([['/ab/2?track=4', 'film.en']]))
  const choose = async (name: string) => {
    await userEvent.click(screen.getByRole('button', { name: t('MediaInfo.Subtitles') }))
    expect(screen.getAllByRole('menuitemradio').map(item => item.textContent)).toEqual([
      t('None'),
      'film.en (en)',
      'film',
    ])
    await userEvent.click(screen.getByRole('menuitemradio', { name }))
  }
  await choose('film')
  expect(shown()).toEqual([['/ab/2?track=5', 'film']])
  await choose(t('None'))
  expect(shown()).toEqual([])
  unmount()
  const again = await open()
  await screen.findByRole('button', { name: t('MediaInfo.Subtitles') })
  expect(again.video.querySelector('track')).toBeNull()
})

test('the next episode is one press away', async () => {
  usualServer()
  await open(SERIES.file_stats![0], SERIES)
  await userEvent.click(screen.getByRole('button', { name: new RegExp(t('NextFile')) }))
  expect(playing.get()?.file.id).toBe(2)
})

test('the last episode has none after it', async () => {
  usualServer()
  await open(SERIES.file_stats![2], SERIES)
  expect(screen.queryByRole('button', { name: new RegExp(t('NextFile')) })).toBeNull()
})

test('says how the download is going', async () => {
  usualServer({ '/cache': { Capacity: 2048, Filled: 1024, Torrent: SERIES } })
  await open(SERIES.file_stats![0], SERIES)
  expect(await screen.findByText(/3 \/ 9 · 2/)).toBeTruthy()
})

test('says so if a film cannot be played, with a link to the file', async () => {
  usualServer()
  const { video } = await open()
  fireEvent.error(video)
  const alert = within(screen.getByRole('alert'))
  expect(alert.getByText(t('PlaybackFailed'))).toBeTruthy()
  expect(alert.getByRole('link').getAttribute('href')).toMatch(/\/stream\/Metropolis\.mp4/)
})

test('the window can be a small one over the page', async () => {
  usualServer()
  vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true } as MediaQueryList)
  await open()
  await userEvent.click(screen.getByRole('button', { name: t('SmallPlayer') }))
  const box = document.querySelector('.player')!
  expect(box.className).toContain('player-small')
  await userEvent.click(screen.getByRole('button', { name: t('BigPlayer') }))
  expect(box.className).not.toContain('player-small')
})

describe('a film that GStreamer converts', () => {
  const answers = {
    '/gst/settings': { built_in: true },
    [probe]: {
      Tracks: [
        { Index: 0, Type: 'audio', Codec: 'ac3', Language: 'rus' },
        { Index: 1, Type: 'audio', Codec: 'ac3', Language: 'eng' },
      ],
    },
  }
  const start = async (others = {}) => {
    const requests = usualServer({ ...answers, ...others })
    const view = await open(mkv, FILM, { audio: 0 })
    await waitFor(() => expect(hls.made).toHaveLength(1))
    return { ...view, requests }
  }

  test('is played from the place that is remembered, and the task ends with the player', async () => {
    const { unmount, requests } = await start({
      '/settings': KEPT,
      '/viewed': [{ hash: FILM.hash, file_index: 1, timecode: 90 }],
    })
    expect(lastHls().source).toMatch(/\/gst\/f+\/master\.m3u8\?index=1&audio=0&sid=\w+$/)
    expect(lastHls().options.startPosition).toBe(90)
    unmount()
    expect(lastHls().isGone).toBe(true)
    await waitFor(() => expect(requests.some(({ path }) => path === '/gst/remove')).toBe(true))
  })

  test('another sound goes on at the same place and with the same subtitles', async () => {
    const { video } = await start()
    act(() => lastHls().listeners.MANIFEST_PARSED('', { subtitleTracks: [{ name: 'Forced', lang: 'ru' }], levels: [] }))
    await begin(video)
    await userEvent.click(screen.getByRole('button', { name: t('MediaInfo.Subtitles') }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: 'Forced (ru)' }))
    expect(lastHls().subtitleTrack).toBe(0)
    act(() => lastHls().listeners.SUBTITLE_TRACK_SWITCH('', { id: 0 }))

    video.currentTime = 500
    await userEvent.click(await screen.findByRole('button', { name: t('GStreamer.AudioTrack') }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: /ENG/ }))
    await waitFor(() => expect(hls.made).toHaveLength(2))
    expect(lastHls().source).toContain('audio=1')
    expect(lastHls().options.startPosition).toBe(500)
    act(() => lastHls().listeners.SUBTITLE_TRACKS_UPDATED('', { subtitleTracks: [{ name: 'Forced', lang: 'ru' }] }))
    expect(lastHls().subtitleTrack).toBe(0)
    expect(JSON.parse(localStorage.getItem('watchHistory')!)[FILM.hash].audio).toBe(1)
  })

  test('the server hears every ten seconds that somebody is still there', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    const { requests, unmount } = await start({ [`/gst/${FILM.hash}/heartbeat`]: '' })
    const beats = () => requests.filter(({ path }) => path.endsWith('/heartbeat')).length
    await act(async () => void (await vi.advanceTimersByTimeAsync(20_500)))
    expect(beats()).toBe(2)
    unmount()
    await vi.advanceTimersByTimeAsync(20_000)
    expect(beats()).toBe(2)
  })

  test('the server hears nothing after the end or if the film cannot be played', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    const { requests, video } = await start({ [`/gst/${FILM.hash}/heartbeat`]: '' })
    const beatsIn = async (seconds: number) => {
      const beats = () => requests.filter(({ path }) => path.endsWith('/heartbeat')).length
      const before = beats()
      await act(async () => void (await vi.advanceTimersByTimeAsync(seconds * 1000)))
      return beats() - before
    }
    await begin(video)
    act(() => void fireEvent(video, new Event('ended')))
    expect(await beatsIn(60)).toBe(0)
    // it is watched once more
    act(() => void fireEvent(video, new Event('play')))
    expect(await beatsIn(20)).toBe(2)
    act(() => lastHls().listeners.ERROR('', { fatal: true, type: 'other', details: '' }))
    expect(screen.getByRole('alert')).toBeTruthy()
    expect(await beatsIn(60)).toBe(0)
  })

  test('a film that the server has forgotten meanwhile is opened again where it was', async () => {
    const { video } = await start()
    await begin(video)
    video.currentTime = 700
    lastHls().source = ''
    const error = { fatal: false, type: 'network', details: 'fragLoadError', response: { code: 502 } }
    act(() => lastHls().listeners.ERROR('', error))
    expect(lastHls().source).toBe('')
    act(() => lastHls().listeners.ERROR('', { ...error, response: { code: 404 } }))
    expect(lastHls().source).toContain('master.m3u8')
    expect(lastHls().options.startPosition).toBe(700)
  })

  test('the server gets time to load the beginning before it is given up', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    await start()
    const fail = () =>
      act(() => lastHls().listeners.ERROR('', { fatal: true, type: 'network', details: 'manifestLoadError' }))
    for (let times = 0; times < 15; times += 1) {
      fail()
      act(() => void vi.advanceTimersByTime(2100))
    }
    expect(screen.queryByRole('alert')).toBeNull()
    fail()
    expect(screen.getByRole('alert')).toBeTruthy()
  })

  test('the browser plays what GStreamer does not know', async () => {
    const { video } = await start()
    const networkDetails = { responseText: 'unsupported video codec' }
    act(() =>
      lastHls().listeners.ERROR('', { fatal: true, type: 'network', details: 'manifestLoadError', networkDetails }),
    )
    expect(lastHls().isGone).toBe(true)
    expect(hls.made).toHaveLength(1)
    expect(video.src).toMatch(/\/stream\/Metropolis\.mkv\?link=f+&index=1&play$/)
    expect(screen.queryByRole('alert')).toBeNull()
    fireEvent.error(video)
    expect(screen.getByRole('alert')).toBeTruthy()
  })

  test('another sound near the end does not begin the film anew', async () => {
    const { video } = await start()
    await begin(video)
    video.currentTime = video.duration - 1
    const place = video.currentTime
    await userEvent.click(await screen.findByRole('button', { name: t('GStreamer.AudioTrack') }))
    await userEvent.click(screen.getByRole('menuitemradio', { name: /ENG/ }))
    await waitFor(() => expect(hls.made).toHaveLength(2))
    fireEvent.loadedMetadata(video)
    expect(video.currentTime).toBe(place)
  })
})

describe('Google Cast', () => {
  test('without HTTPS the button explains why, and the film plays here', async () => {
    usualServer()
    const { video } = await open()
    expect(screen.getByRole('button', { name: t('GoogleCast.HTTPS') })).toBeTruthy()
    expect(video.src).toContain('/stream/')
  })

  test('the controls are those of the TV; afterwards the film goes on here', async () => {
    usualServer()
    vi.mocked(useCast).mockReturnValue({ ...cast, error: '', isReady: true, isAvailable: true })
    const { video, rerender, onClose } = await open()
    await begin(video)
    await userEvent.click(screen.getByRole('button', { name: t('GoogleCast.Start') }))
    expect(cast.start).toHaveBeenCalled()

    const again = () => rerender(<Player film={{ torrent: FILM, file: mp4 }} onClose={onClose} />)
    vi.mocked(useCast).mockReturnValue({ ...cast, error: '', isConnected: true, time: 50, duration: 90 })
    again()
    await userEvent.click(screen.getByRole('button', { name: t('Pause') }))
    expect(cast.toggle).toHaveBeenCalled()
    press('ArrowRight')
    await waitFor(() => expect(cast.seek).toHaveBeenCalledWith(60))
    await userEvent.click(screen.getByRole('button', { name: t('GoogleCast.Disconnect') }))
    expect(cast.disconnect).toHaveBeenCalled()

    vi.mocked(useCast).mockReturnValue({ ...cast, error: '' })
    again()
    expect(video.currentTime).toBe(50)
  })
})

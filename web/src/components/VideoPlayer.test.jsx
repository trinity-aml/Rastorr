import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'

import VideoPlayer from './VideoPlayer'

jest.mock('react-i18next', () => ({
  ...jest.requireActual('react-i18next'),
  useTranslation: () => ({ t: key => key }),
}))
jest.mock('utils/MediaBase', () => ({ ...jest.requireActual('utils/MediaBase'), useExternalMediaBase: () => null }))
jest.mock('utils/GoogleCast', () => ({
  ...jest.requireActual('utils/GoogleCast'),
  loadCastSdk: () =>
    global.window.isSecureContext
      ? Promise.resolve(global.window.cast.framework.CastContext.getInstance())
      : Promise.reject(new Error('HTTPS')),
}))

let container
let session
let request
let resolveLoad
let rejectLoad
let context
let remote
let controller
let pause

beforeEach(() => {
  Object.defineProperty(window, 'isSecureContext', { configurable: true, value: true })
  pause = jest.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {})
  jest.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockReturnValue('probably')
  container = document.createElement('div')
  document.body.appendChild(container)
  session = {
    addEventListener: () => {},
    removeEventListener: () => {},
    getMediaSession: () => session.media,
    loadMedia: jest.fn(value => {
      request = value
      return new Promise((resolve, reject) => {
        resolveLoad = resolve
        rejectLoad = reject
      })
    }),
    endSession: jest.fn(),
  }
  context = {
    getCurrentSession: () => session,
    requestSession: jest.fn(() => Promise.resolve()),
    getCastState: () => 'AVAILABLE',
    addEventListener: () => {},
    removeEventListener: () => {},
  }
  remote = { isConnected: true, isPaused: false, currentTime: 12, duration: 90, canPause: true, canSeek: true }
  controller = { addEventListener: () => {}, removeEventListener: () => {}, playOrPause: jest.fn(), seek: jest.fn() }
  window.cast = {
    framework: {
      CastContext: { getInstance: () => context },
      CastContextEventType: { CAST_STATE_CHANGED: 'cast', SESSION_STATE_CHANGED: 'session' },
      SessionEventType: { MEDIA_SESSION: 'media_session' },
      CastState: { NO_DEVICES_AVAILABLE: 'NONE' },
      RemotePlayer: function RemotePlayer() {
        return remote
      },
      RemotePlayerController: function RemotePlayerController() {
        return controller
      },
      RemotePlayerEventType: { ANY_CHANGE: 'remote' },
    },
  }
  window.chrome = {
    cast: {
      ErrorCode: { CANCEL: 'cancel' },
      media: {
        MediaInfo: function MediaInfo(url, mime) {
          this.contentId = url
          this.contentType = mime
        },
        LoadRequest: function LoadRequest(media) {
          this.media = media
        },
        GenericMediaMetadata: function GenericMediaMetadata() {},
      },
    },
  }
})

afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
  jest.restoreAllMocks()
})

const render = async () => {
  await act(async () => {
    mountComponent(
      <VideoPlayer videoSrc='https://media.example/sample.mp4' title='Sample' initiallyOpen showTrigger={false} />,
      container,
    )
  })
}
const click = async label => {
  const button = document.querySelector(`button[aria-label="${label}"]`)
  expect(button).not.toBeNull()
  await act(async () => {
    Simulate.click(button)
  })
}
const accept = async () => {
  session.media = { mediaSessionId: 1, media: request.media }
  await act(async () => resolveLoad())
}

test('player Cast control sends current video and only pauses local video after successful LOAD', async () => {
  await render()
  expect(session.loadMedia).not.toHaveBeenCalled()
  await click('GoogleCast.Start')
  expect(request.media.contentId).toBe('https://media.example/sample.mp4')
  expect(pause).not.toHaveBeenCalled()
  await accept()
  expect(pause).toHaveBeenCalledTimes(1)
  expect(document.querySelector('button[aria-label="GoogleCast.Disconnect"]')).not.toBeNull()
})

test.each(['cancel', 'load'])('player preserves local playback on %s failure', async failure => {
  if (failure === 'cancel') context.requestSession.mockRejectedValueOnce('cancel')
  await render()
  await click('GoogleCast.Start')
  if (failure === 'load') await act(async () => rejectLoad(new Error('receiver failed')))
  expect(pause).not.toHaveBeenCalled()
  expect(document.querySelector('button[aria-label="GoogleCast.Disconnect"]')).toBeNull()
  expect(document.body.textContent.includes('GoogleCast.Load')).toBe(failure === 'load')
})

test('connected controls and keyboard seek use receiver state; disconnect stops only on request', async () => {
  await render()
  await click('GoogleCast.Start')
  await accept()
  await click('Pause')
  expect(controller.playOrPause).toHaveBeenCalledTimes(1)
  const press = () => act(() => document.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight' })))
  press()
  expect(remote.currentTime).toBe(12) // the pointer is over the page behind the player
  act(() => {
    document.querySelector('.MuiDialog-paper').dispatchEvent(new MouseEvent('mouseover', { bubbles: true }))
  })
  press()
  expect(remote.currentTime).toBe(22)
  expect(controller.seek).toHaveBeenCalledTimes(1)
  await click('GoogleCast.Disconnect')
  expect(session.endSession).toHaveBeenCalledWith(true)
})

test('after casting the film goes on here from where it was on the TV', async () => {
  let update
  controller.addEventListener = (_, listener) => {
    update = listener
  }
  await render()
  await click('GoogleCast.Start')
  await accept()
  remote.currentTime = 50
  act(() => update())
  Object.assign(remote, { isConnected: false, currentTime: 0 })
  session.media = null
  act(() => update())
  expect(document.querySelector('button[aria-label="GoogleCast.Disconnect"]')).toBeNull()
  expect(document.querySelector('video').currentTime).toBe(50)
})

test('insecure HTTP retains local video and explains HTTPS without a working Cast control', async () => {
  Object.defineProperty(window, 'isSecureContext', { configurable: true, value: false })
  await render()
  expect(document.querySelector('video').src).toBe('https://media.example/sample.mp4')
  expect(document.body.textContent).toContain('GoogleCast.HTTPS')
  expect(context.requestSession).not.toHaveBeenCalled()
  expect(session.loadMedia).not.toHaveBeenCalled()
})

describe('a film of a torrent', () => {
  const tracks = [
    { index: 4, url: '/subs/ab/2?track=4', lang: 'en', name: 'film.en.srt', title: 'film.en' },
    { index: 5, url: '/subs/ab/2?track=5', lang: 'und', name: 'film.srt', title: 'film' },
  ]
  const answers = {
    '/subs/ab/2': tracks,
    '/settings': { TrackTimecode: true },
    '/viewed': [{ hash: 'ab', file_index: 2, timecode: 40 }],
  }
  const open = async () => {
    await act(async () => {
      mountComponent(
        <VideoPlayer
          hash='ab'
          fileId={2}
          videoSrc='https://media.example/film.mp4'
          title='Film'
          initiallyOpen
          showTrigger={false}
        />,
        container,
      )
    })
    return document.querySelector('video')
  }

  beforeEach(() => {
    global.fetch = jest.fn(url =>
      Promise.resolve({ ok: true, json: () => Promise.resolve(answers[new URL(url, window.location.href).pathname]) }),
    )
  })
  afterEach(() => {
    localStorage.clear()
    delete global.fetch
  })

  test('has the subtitle files next to it as WebVTT', async () => {
    const video = await open()
    const shown = () => Array.from(video.querySelectorAll('track')).map(({ src, label }) => [src, label])
    const choose = async text => {
      await act(async () => {
        Simulate.click(document.querySelector('button[title="GStreamer.Subtitles"]'))
      })
      const items = Array.from(document.querySelectorAll('[role="menuitem"]'))
      expect(items.map(item => item.textContent)).toEqual(['None', 'film.en (en)', 'film'])
      await act(async () => {
        Simulate.click(items.find(item => item.textContent === text))
      })
    }
    // the first one, as none is in the language of the page
    expect(shown()).toEqual([['http://localhost/subs/ab/2?track=4', 'film.en']])
    await choose('film')
    expect(shown()).toEqual([['http://localhost/subs/ab/2?track=5', 'film']])
    await choose('None')
    expect(shown()).toEqual([])
    expect(localStorage.getItem('isSubtitlesOff')).toBe('true')
  })

  test('goes on where it was left once its length is known', async () => {
    const video = await open()
    expect(video.currentTime).toBe(0)
    Object.defineProperty(video, 'readyState', { configurable: true, value: 1 })
    Object.defineProperty(video, 'duration', { configurable: true, value: 100 })
    act(() => Simulate.loadedMetadata(video))
    expect(video.currentTime).toBe(40)
  })

  test('starts anew after the credits', async () => {
    const video = await open()
    Object.defineProperty(video, 'readyState', { configurable: true, value: 1 })
    Object.defineProperty(video, 'duration', { configurable: true, value: 41 })
    act(() => Simulate.loadedMetadata(video))
    expect(video.currentTime).toBe(0)
  })
})

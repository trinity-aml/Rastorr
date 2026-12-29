import ReactDOM from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'
import axios from 'axios'

import TorrentCard from './index'

let mockGStreamer = false
let mockPlayAction = ''

jest.mock('axios')
jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({
  useTranslation: () => ({ t: key => key }),
}))
jest.mock('components/DialogTorrentDetailsContent', () => () => null)
jest.mock('components/Add/AddDialog', () => () => null)
jest.mock('style/CustomMaterialUiStyles', () => ({ StyledDialog: () => null }))
jest.mock('utils/useOnStandaloneAppOutsideClick', () => () => null)
jest.mock('utils/PlayerPreferences', () => ({
  useBooleanPlayerPreference: () => false,
  usePlayerPreference: () => mockPlayAction,
}))
jest.mock('utils/GStreamer', () => ({
  useGStreamerRuntime: () => ({ built_in: mockGStreamer }),
  shouldUseGStreamerPlayer: path => mockGStreamer && path.endsWith('.mkv'),
  gstreamerMasterUrl: (hash, id) => `/gst/${hash}/${id}`,
  gstreamerHeartbeatUrl: () => '',
  gstreamerReleaseUrl: () => '',
}))
jest.mock('utils/MediaBase', () => ({
  useExternalMediaBase: () => '',
  externalLink: link => new URL(link, 'http://host/'),
}))
jest.mock('components/VideoPlayer', () => ({ videoSrc, onClose }) => (
  <button type='button' data-player={videoSrc} onClick={onClose}>
    Close player
  </button>
))
jest.mock('./style', () => {
  const React = jest.requireActual('react')
  const Box = React.forwardRef(({ children }, ref) => <div ref={ref}>{children}</div>)
  return {
    TorrentCard: Box,
    TorrentCardButtons: Box,
    TorrentCardDescription: Box,
    TorrentCardPoster: Box,
    StatusIndicators: Box,
    ResumeButton: ({ children, ...props }) => (
      <button type='button' {...props}>
        {children}
      </button>
    ),
    StyledButton: React.forwardRef(({ children, ...props }, ref) => (
      <button type='button' ref={ref} {...props}>
        {children}
      </button>
    )),
  }
})
jest.mock('@material-ui/core', () => {
  const actual = jest.requireActual('@material-ui/core')
  return {
    ...actual,
    Menu: ({ open, children, onClose }) =>
      open ? (
        <div role='menu'>
          <button type='button' onClick={onClose}>
            Close menu
          </button>
          {children}
        </div>
      ) : null,
  }
})

const files = [
  { id: 17, path: 'Sample.S01E02.mp4', length: 200 },
  { id: 3, path: 'Sample.S01E01.mp4', length: 100 },
]
const torrent = { hash: 'hash-a', title: 'Sample', file_stats: files }
const deferred = () => {
  let resolve
  let reject
  const promise = new Promise((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}
let container
const render = (value = torrent, props) =>
  act(() => {
    ReactDOM.render(<TorrentCard torrent={value} {...props} />, container)
  })
const button = text => Array.from(container.querySelectorAll('button')).find(el => el.textContent === text)
const click = text => act(() => Simulate.click(button(text)))
const items = () => Array.from(container.querySelectorAll('[role="menuitem"]'))
const flush = async () =>
  act(async () => {
    await Promise.resolve()
  })

beforeEach(() => {
  container = document.createElement('div')
  document.body.appendChild(container)
  axios.post.mockReset()
  axios.post.mockResolvedValue({ data: [] })
  // like a browser, that is no Matroska
  jest
    .spyOn(HTMLMediaElement.prototype, 'canPlayType')
    .mockImplementation(type => (type === 'video/mp4' ? 'maybe' : ''))
})
afterEach(() => {
  mockGStreamer = false
  mockPlayAction = ''
  delete document.execCommand
  jest.restoreAllMocks()
  act(() => {
    ReactDOM.unmountComponentAtNode(container)
  })
  container.remove()
})

test('loads viewed IDs only on open, keeps file order and uses a compact accessible mark', async () => {
  axios.post.mockResolvedValue({ data: [{ file_index: 3 }] })
  render()
  expect(axios.post).not.toHaveBeenCalled()
  click('Play')
  await flush()
  expect(axios.post).toHaveBeenCalledWith(expect.stringContaining('/viewed'), {
    action: 'list',
    hash: 'hash-a',
  })
  expect(items().map(el => el.textContent)).toEqual(['S01E02 - Sample200 B', 'S01E01 - Sample100 B'])
  expect(items()[0].querySelector('[aria-label="Viewed"]')).toBeNull()
  expect(items()[1].querySelector('[aria-label="Viewed"]').getAttribute('aria-hidden')).toBe('false')
  expect(container.textContent).not.toContain('Viewed')
  act(() => Simulate.click(items()[1]))
  expect(container.querySelector('[data-player]').getAttribute('data-player')).toContain('index=3')
  click('Close player')
  axios.post.mockResolvedValue({ data: [{ file_index: 17 }] })
  click('Play')
  await flush()
  expect(axios.post).toHaveBeenCalledTimes(2)
  expect(items()[0].querySelector('[aria-label="Viewed"]')).not.toBeNull()
  expect(items()[1].querySelector('[aria-label="Viewed"]')).toBeNull()
})

test('loading and failures remain unknown, do not block playback, and retry on reopen', async () => {
  const request = deferred()
  axios.post.mockReturnValueOnce(request.promise)
  render()
  click('Play')
  expect(container.querySelector('[role="status"]')).not.toBeNull()
  await act(async () => {
    request.reject(new Error('offline'))
  })
  expect(container.querySelector('[role="status"]')).not.toBeNull()
  expect(items()).toHaveLength(2)
  act(() => Simulate.click(items()[0]))
  expect(container.querySelector('[data-player]')).not.toBeNull()
  click('Close player')
  click('Play')
  await flush()
  expect(container.querySelector('[role="status"]')).toBeNull()
  expect(container.querySelector('[aria-label="Viewed"]')).toBeNull()
})

test('ignores stale responses on close/reopen and hash changes', async () => {
  const old = deferred()
  const current = deferred()
  axios.post.mockReturnValueOnce(old.promise).mockReturnValueOnce(current.promise)
  render()
  click('Play')
  click('Close menu')
  click('Play')
  await act(async () => {
    current.resolve({ data: [{ file_index: 17 }] })
  })
  await act(async () => {
    old.resolve({ data: [{ file_index: 3 }] })
  })
  expect(items()[0].querySelector('[aria-label="Viewed"]')).not.toBeNull()
  const next = deferred()
  axios.post.mockReturnValueOnce(next.promise)
  render({ ...torrent, hash: 'hash-b' })
  expect(container.querySelector('[aria-label="Viewed"]')).toBeNull()
  await act(async () => {
    next.resolve({ data: [] })
  })
  expect(container.querySelector('[aria-label="Viewed"]')).toBeNull()
})

test('a pending response for the previous hash cannot mark the new torrent', async () => {
  const previous = deferred()
  const next = deferred()
  axios.post.mockReturnValueOnce(previous.promise).mockReturnValueOnce(next.promise)
  render()
  click('Play')
  render({ ...torrent, hash: 'hash-b' })
  await act(async () => {
    previous.resolve({ data: [{ file_index: 3 }] })
  })
  expect(container.querySelector('[aria-label="Viewed"]')).toBeNull()
  expect(container.querySelector('[role="status"]')).not.toBeNull()
  await act(async () => {
    next.resolve({ data: [{ file_index: 17 }] })
  })
  expect(items()[0].querySelector('[aria-label="Viewed"]')).not.toBeNull()
})

test.each([null, []])('accepts an empty history response: %p', async data => {
  axios.post.mockResolvedValue({ data })
  render()
  click('Play')
  await flush()
  expect(container.querySelector('[role="status"]')).toBeNull()
  expect(container.querySelector('[aria-label="Viewed"]')).toBeNull()
})

test.each([{}, [null], [{ file_index: '3' }]])('keeps malformed history unknown: %p', async data => {
  axios.post.mockResolvedValue({ data })
  render()
  click('Play')
  await flush()
  expect(container.querySelector('[role="status"]').getAttribute('aria-label')).toContain('Error')
  expect(items()).toHaveLength(2)
})

test('pending history is harmless after unmount', async () => {
  const request = deferred()
  axios.post.mockReturnValueOnce(request.promise)
  render()
  click('Play')
  act(() => {
    ReactDOM.unmountComponentAtNode(container)
  })
  const error = jest.spyOn(console, 'error').mockImplementation(() => {})
  await act(async () => {
    request.resolve({ data: [{ file_index: 3 }] })
  })
  expect(error).not.toHaveBeenCalled()
  error.mockRestore()
})

const matroska = [
  { id: 1, path: 'Sample.S01E01.mkv', length: 100 },
  { id: 2, path: 'Sample.S01E02.mkv', length: 200 },
]

test.each([1, 2])('without GStreamer there is no Play for files the browser cannot play: %p', count => {
  render({ ...torrent, file_stats: matroska.slice(0, count) })
  expect(button('Play')).toBeUndefined()
  expect(container.querySelector('[data-player]')).toBeNull()
  expect(button('Playlist')).toBeDefined()
})

test('without GStreamer the menu has only files the browser can play', async () => {
  render({ ...torrent, file_stats: [...matroska, files[0]] })
  click('Play')
  await flush()
  expect(items().map(el => el.textContent)).toEqual(['S01E02 - Sample200 B'])
  act(() => Simulate.click(items()[0]))
  expect(container.querySelector('[data-player]').getAttribute('data-player')).toContain('index=17')
})

test('with GStreamer all files are in the menu', async () => {
  mockGStreamer = true
  render({ ...torrent, file_stats: [...matroska, files[0]] })
  click('Play')
  await flush()
  expect(items()).toHaveLength(3)
})

test('a film that was left goes on from the poster', () => {
  render(torrent, { resume: { file: files[0], position: 754 } })
  const resume = container.querySelector('button[aria-label="ContinueFrom"]')
  expect(resume.textContent).toBe('12:34')
  act(() => Simulate.click(resume))
  expect(container.querySelector('[data-player]').dataset.player).toContain('index=17')
})

test('Play can copy the link, also of files that the browser cannot play', async () => {
  mockPlayAction = 'copy'
  let copied
  document.execCommand = jest.fn(() => {
    copied = window.getSelection().toString()
    return true
  })
  render({ hash: 'hash-a', title: 'Film', file_stats: [{ id: 1, path: 'Film.avi', length: 5 }] })
  click('Play')
  expect(document.execCommand).toHaveBeenCalledWith('copy')
  // the host depends on what the page is built for
  expect(copied).toMatch(/^http:\/\/[^/]+\/stream\/Film\.avi\?link=hash-a&index=1&play$/)
  expect(document.body.textContent).toContain('Copied')
  expect(container.querySelector('[data-player]')).toBeNull()

  document.execCommand.mockClear()
  render({ hash: 'hash-b', title: 'Show', file_stats: files })
  click('Play')
  await flush()
  act(() => Simulate.click(items()[1]))
  expect(copied).toContain('index=3')
})

test('Play asks for the files first if they are not known, whatever opens them', async () => {
  mockPlayAction = 'copy'
  document.execCommand = jest.fn(() => true)
  axios.post.mockResolvedValue({ data: { file_stats: [{ id: 1, path: 'Film.avi', length: 5 }] } })
  render({ hash: 'hash-a', title: 'Film' })
  await act(async () => Simulate.click(button('Play')))
  expect(document.execCommand).toHaveBeenCalledWith('copy')
})

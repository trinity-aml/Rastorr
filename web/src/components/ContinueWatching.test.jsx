import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'

import ContinueWatching from './ContinueWatching'

jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({ useTranslation: () => ({ t: key => key }) }))
jest.mock('utils/GStreamer', () => ({ useGStreamerRuntime: () => ({}), shouldUseGStreamerPlayer: () => false }))
jest.mock('./App/style', () => ({
  HeaderToggle: ({ as, children, ...props }) => (
    <button type='button' {...props}>
      {children}
    </button>
  ),
}))
jest.mock('./VideoPlayer', () => ({ videoSrc, title, onClose }) => (
  <button type='button' data-player={videoSrc} title={title} onClick={onClose}>
    Close player
  </button>
))

let container
const unfinished = [
  { torrent: { hash: 'ab', title: 'Show' }, file: { id: 2, path: 'Show/Show.S01E02.mp4' }, position: 3754 },
  { torrent: { hash: 'cd', name: 'Film' }, file: { id: 1, path: 'Film.mp4' }, position: 65 },
]
const render = props =>
  act(() => {
    mountComponent(<ContinueWatching unfinished={unfinished} {...props} />, container)
  })
const open = () => act(() => Simulate.click(container.querySelector('button[aria-label="ContinueWatching"]')))
const player = () => container.querySelector('[data-player]')

beforeEach(() => {
  global.fetch = jest.fn(() => Promise.resolve({ ok: true }))
  container = document.createElement('div')
  document.body.appendChild(container)
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
  delete global.fetch
})

test('a film goes on with one click', () => {
  render()
  open()
  const items = Array.from(document.querySelectorAll('.MuiListItem-button'))
  expect(items.map(item => item.textContent)).toEqual(['ShowS01E02 · 1:02:34', 'Film1:05'])
  act(() => Simulate.click(items[0]))
  expect(player().dataset.player).toContain('Show.S01E02.mp4?link=ab&index=2')
  expect(player().title).toBe('Show · S01E02')
  // the player stays when its film is no longer in the list
  render({ unfinished: [] })
  expect(container.querySelector('button[aria-label="ContinueWatching"]')).toBeNull()
  act(() => Simulate.click(player()))
  expect(player()).toBeNull()
})

test('what is removed from the list stays marked as viewed', async () => {
  render()
  open()
  await act(async () => Simulate.click(document.querySelectorAll('button[aria-label="RemoveFromList"]')[1]))
  const [, { body }] = global.fetch.mock.calls[0]
  expect(JSON.parse(body)).toEqual({ action: 'set', hash: 'cd', file_index: 1, timecode: 0 })
  expect(player()).toBeNull()
})

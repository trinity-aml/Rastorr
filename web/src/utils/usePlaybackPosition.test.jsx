import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act } from 'react-dom/test-utils'

import usePlaybackPosition, { isNearEnd } from './usePlaybackPosition'

let container
let start
let time
let duration
let isKept
let viewed

const Player = ({ isOpen = true, isPlaying = false, fileId = 2 }) => {
  start = usePlaybackPosition({
    hash: 'ab',
    fileId,
    isOpen,
    isPlaying,
    getTime: () => time,
    getDuration: () => duration,
  })
  return null
}
const show = element =>
  act(async () => {
    mountComponent(element, container)
  })
const saved = () =>
  global.fetch.mock.calls
    .map(([, { body, keepalive }]) => ({ ...JSON.parse(body), keepalive }))
    .filter(({ action }) => action === 'set')
const saves = timecode => ({ action: 'set', hash: 'ab', file_index: 2, timecode, keepalive: true })

beforeEach(() => {
  jest.useFakeTimers()
  time = NaN
  duration = 7000
  isKept = true
  viewed = [
    { hash: 'ab', file_index: 1, timecode: 700 },
    { hash: 'ab', file_index: 2, timecode: 1200.5 },
  ]
  global.fetch = jest.fn(url =>
    Promise.resolve({ json: () => Promise.resolve(url.endsWith('/settings') ? { TrackTimecode: isKept } : viewed) }),
  )
  container = document.createElement('div')
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  jest.useRealTimers()
  delete global.fetch
})

test('a film goes on where it was left, and the position is remembered', async () => {
  mountComponent(<Player />, container)
  expect(start).toBeUndefined()
  await show(<Player />)
  expect(start).toBe(1200.5)

  // closed before it has started
  await show(<Player isOpen={false} />)
  expect(saved()).toEqual([])
  expect(start).toBeUndefined()

  await show(<Player isPlaying />)
  time = 1203
  await show(<Player isPlaying />)
  jest.advanceTimersByTime(15000)
  expect(saved()).toEqual([])
  time = 1216.9
  jest.advanceTimersByTime(15000)
  expect(saved()).toEqual([saves(1216)])
  time = 1230
  // paused, and closed at the same place
  await show(<Player />)
  await show(<Player isOpen={false} />)
  expect(saved()).toEqual([saves(1216), saves(1230)])
})

test('a film that was watched to the end has no position', async () => {
  await show(<Player isPlaying />)
  time = 6800
  await show(<Player isOpen={false} />)
  expect(saved()).toEqual([saves(0)])
})

test('closing the page saves the position', async () => {
  await show(<Player isPlaying />)
  time = 1500
  window.dispatchEvent(new Event('pagehide'))
  expect(saved()).toEqual([saves(1500)])
})

test('nothing is remembered if the setting is off', async () => {
  isKept = false
  await show(<Player isPlaying />)
  expect(start).toBe(0)
  time = 500
  jest.advanceTimersByTime(60000)
  await show(<Player isOpen={false} />)
  expect(saved()).toEqual([])
})

test('a film starts at the beginning if it is new, has just begun, or the server does not answer', async () => {
  viewed = null
  await show(<Player />)
  expect(start).toBe(0)
  viewed = [{ file_index: 2, timecode: 9 }]
  await show(<Player isOpen={false} />)
  await show(<Player />)
  expect(start).toBe(0)
  await show(<Player isOpen={false} />)
  global.fetch.mockImplementation(() => Promise.reject(new Error('offline')))
  await show(<Player />)
  expect(start).toBe(0)
})

test('a film does not wait for a slow server', async () => {
  let answer
  global.fetch.mockImplementation(
    () =>
      new Promise(resolve => {
        answer = resolve
      }),
  )
  await show(<Player />)
  act(() => jest.advanceTimersByTime(2900))
  expect(start).toBeUndefined()
  act(() => jest.advanceTimersByTime(200))
  expect(start).toBe(0)
  await act(async () => answer({ json: () => Promise.resolve({}) }))
  expect(start).toBe(0)
})

test('credits are not worth going on with', () => {
  expect([isNearEnd(5700, 6000), isNearEnd(5000, 6000), isNearEnd(5700, NaN), isNearEnd(10, Infinity)]).toEqual([
    true,
    false,
    false,
    false,
  ])
})

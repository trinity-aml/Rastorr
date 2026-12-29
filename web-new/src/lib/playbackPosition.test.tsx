import { act, renderHook } from '@testing-library/react'

import { isNearEnd, usePlaybackPosition } from './playbackPosition'
import type { ViewedFile } from './types'

let time: number
let isKept: boolean
let viewed: Partial<ViewedFile>[] | null

const open = async (isPlaying = false) => {
  const hook = renderHook(
    (props: { isPlaying: boolean }) =>
      usePlaybackPosition({ hash: 'ab', file: 2, ...props, getTime: () => time, getDuration: () => 7000 }),
    { initialProps: { isPlaying } },
  )
  const before = hook.result.current
  await act(async () => void (await vi.advanceTimersByTimeAsync(0)))
  return { ...hook, before }
}
const saved = () =>
  vi
    .mocked(fetch)
    .mock.calls.map(([, options]) => ({ ...JSON.parse(String(options?.body)), keepalive: options?.keepalive }))
    .filter(({ action }) => action === 'set')
const saves = (timecode: number) => ({ action: 'set', hash: 'ab', file_index: 2, timecode, keepalive: true })

beforeEach(() => {
  vi.useFakeTimers()
  time = 0
  isKept = true
  viewed = [
    { hash: 'ab', file_index: 1, timecode: 700 },
    { hash: 'ab', file_index: 2, timecode: 1200.5 },
  ]
  vi.stubGlobal(
    'fetch',
    vi.fn(
      async (url: string) =>
        new Response(JSON.stringify(url.endsWith('/settings') ? { TrackTimecode: isKept } : viewed)),
    ),
  )
})
afterEach(() => void vi.useRealTimers())

test('a film goes on where it was left, and the position is remembered', async () => {
  const closed = await open()
  expect(closed.before).toBeUndefined()
  expect(closed.result.current).toBe(1200.5)
  // before it has started
  closed.unmount()
  expect(saved()).toEqual([])

  const player = await open(true)
  time = 1203
  vi.advanceTimersByTime(15000)
  expect(saved()).toEqual([])
  time = 1216.9
  vi.advanceTimersByTime(15000)
  expect(saved()).toEqual([saves(1216)])
  time = 1230
  // paused, and closed at the same place
  player.rerender({ isPlaying: false })
  player.unmount()
  expect(saved()).toEqual([saves(1216), saves(1230)])
})

test('a film that was watched to the end has no position', async () => {
  const player = await open(true)
  time = 6800
  player.unmount()
  expect(saved()).toEqual([saves(0)])
})

test('closing the page saves the position', async () => {
  await open(true)
  time = 1500
  window.dispatchEvent(new Event('pagehide'))
  expect(saved()).toEqual([saves(1500)])
})

test('nothing is remembered if the setting is off', async () => {
  isKept = false
  const player = await open(true)
  expect(player.result.current).toBe(0)
  time = 500
  vi.advanceTimersByTime(60000)
  player.unmount()
  expect(saved()).toEqual([])
})

test('a film starts at the beginning if it is new, has just begun, or the server does not answer', async () => {
  viewed = null
  expect((await open()).result.current).toBe(0)
  viewed = [{ file_index: 2, timecode: 9 }]
  expect((await open()).result.current).toBe(0)
  vi.mocked(fetch).mockRejectedValue(new Error('offline'))
  expect((await open()).result.current).toBe(0)
})

test('a film does not wait for a slow server', async () => {
  vi.mocked(fetch).mockImplementation(() => new Promise(() => {}))
  const { result } = await open()
  act(() => void vi.advanceTimersByTime(2900))
  expect(result.current).toBeUndefined()
  act(() => void vi.advanceTimersByTime(200))
  expect(result.current).toBe(0)
})

test('credits are not worth going on with', () => {
  expect([isNearEnd(5700, 6000), isNearEnd(5000, 6000), isNearEnd(5700, NaN), isNearEnd(10, Infinity)]).toEqual([
    true,
    false,
    false,
    false,
  ])
})

import { cleanup, render } from '@testing-library/react'

import { useRelease } from './release'

const Player = ({ src = '/remove', isKept = false }) => {
  useRelease(src, isKept)
  return null
}
const hide = (persisted: boolean) => window.dispatchEvent(Object.assign(new Event('pagehide'), { persisted }))
const requests = () => {
  vi.runAllTimers()
  return vi.mocked(fetch).mock.calls.map(([src]) => src)
}

beforeEach(() => void vi.useFakeTimers())
afterEach(() => {
  cleanup()
  vi.runAllTimers()
  vi.useRealTimers()
})

test('a closed player is released once', () => {
  const { unmount } = render(<Player />)
  expect(requests()).toEqual([])
  unmount()
  expect(requests()).toEqual(['/remove'])
})

test('another episode takes the place of the one before', () => {
  const { rerender, unmount } = render(<Player key='1' />)
  rerender(<Player key='2' />)
  expect(requests()).toEqual([])
  unmount()
  expect(requests()).toEqual(['/remove'])
})

test('a player without GStreamer has nothing to release', () => {
  render(<Player src='' />).unmount()
  hide(false)
  expect(requests()).toEqual([])
})

test('a TV goes on when the player is closed', () => {
  const { rerender, unmount } = render(<Player />)
  rerender(<Player isKept />)
  hide(false)
  unmount()
  expect(requests()).toEqual([])
})

test('the player is released with the page unless it may come back', () => {
  render(<Player />)
  hide(true)
  expect(requests()).toEqual([])
  hide(false)
  expect(requests()).toEqual(['/remove'])
})

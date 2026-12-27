import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act } from 'react-dom/test-utils'

import useRelease from './useRelease'

const Player = ({ src = '/remove', isOpen = true, isKept = false }) => {
  useRelease(src, isOpen, isKept)
  return null
}

let container
const show = element => act(() => mountComponent(element, container))
const hide = persisted => window.dispatchEvent(Object.assign(new Event('pagehide'), { persisted }))
const requests = () => {
  jest.runAllTimers()
  return global.fetch.mock.calls.map(([src]) => src)
}

beforeEach(() => {
  jest.useFakeTimers()
  global.fetch = jest.fn(() => Promise.resolve())
  container = document.createElement('div')
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  jest.runAllTimers()
  jest.useRealTimers()
  delete global.fetch
})

test('a closed player is released once', () => {
  show(<Player />)
  expect(requests()).toEqual([])
  show(<Player isOpen={false} />)
  expect(requests()).toEqual(['/remove'])
  show(null)
  expect(requests()).toEqual(['/remove'])
})

test('another episode takes the place of the one before', () => {
  show(<Player key='1' />)
  show(<Player key='2' />)
  expect(requests()).toEqual([])
  show(null)
  expect(requests()).toEqual(['/remove'])
})

test('a player without GStreamer has nothing to release', () => {
  show(<Player src='' />)
  show(null)
  hide(false)
  expect(requests()).toEqual([])
})

test('a TV goes on when the player is closed', () => {
  show(<Player />)
  show(<Player isKept />)
  hide(false)
  show(<Player isOpen={false} isKept />)
  expect(requests()).toEqual([])
})

test('the player is released with the page unless it may come back', () => {
  show(<Player />)
  hide(true)
  expect(requests()).toEqual([])
  hide(false)
  expect(requests()).toEqual(['/remove'])
})

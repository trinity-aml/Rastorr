import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act } from 'react-dom/test-utils'

import { removeViewed, setViewed, useViewed } from './viewed'

let container
let viewed
let onServer
let answers

const List = ({ hash }) => {
  viewed = useViewed(hash)
  return null
}
const requests = () => global.fetch.mock.calls.map(([, { body }]) => JSON.parse(body))
const settle = () =>
  act(async () => {
    await Promise.resolve()
  })

beforeEach(async () => {
  onServer = [{ hash: 'ab', file_index: 1, timecode: 5 }]
  answers = null
  global.fetch = jest.fn(() => {
    const answer = { json: () => Promise.resolve(onServer) }
    return answers ? new Promise(resolve => answers.push(() => resolve(answer))) : Promise.resolve(answer)
  })
  container = document.createElement('div')
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  delete global.fetch
})

test('the list follows changes that are made here and by others', async () => {
  mountComponent(<List hash='ab' />, container)
  await settle()
  expect(requests()).toEqual([{ action: 'list', hash: 'ab' }])
  expect(viewed).toEqual(onServer)
  const known = viewed

  await act(() => setViewed('ab', 1, 7.9))
  expect(requests().slice(1)).toEqual([
    { action: 'set', hash: 'ab', file_index: 1, timecode: 7 },
    { action: 'list', hash: 'ab' },
  ])
  // nothing to draw again
  expect(viewed).toBe(known)

  onServer = null
  await act(() => removeViewed('ab', 1))
  expect(viewed).toEqual([])

  onServer = [{ hash: 'ab', file_index: 2, timecode: 0 }]
  window.dispatchEvent(new Event('focus'))
  await settle()
  expect(viewed).toEqual(onServer)
})

test('a late answer does not bring back the old list', async () => {
  answers = []
  mountComponent(<List />, container)
  await settle()
  expect(requests()).toEqual([{ action: 'list' }])
  window.dispatchEvent(new Event('focus'))
  onServer = [{ hash: 'cd', file_index: 3, timecode: 0 }]
  answers[1]()
  await settle()
  const newest = onServer
  onServer = []
  answers[0]()
  await settle()
  expect(viewed).toEqual(newest)
})

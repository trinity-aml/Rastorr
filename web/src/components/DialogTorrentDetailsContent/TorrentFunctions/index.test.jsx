import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'

import TorrentFunctions from './index'

jest.mock('react-i18next', () => ({ useTranslation: () => ({ t: key => key }) }))
jest.mock('./style', () => ({
  MainSectionButtonGroup: ({ children }) => <div>{children}</div>,
  SmallLabel: ({ children }) => <div>{children}</div>,
}))
jest.mock('../style', () => ({ SectionSubName: ({ children }) => <div>{children}</div> }))

let container
const files = [1, 2, 3].map(id => ({ id, path: `Show/Show S01E0${id}.mkv` }))
const render = props =>
  act(() => {
    mountComponent(<TorrentFunctions hash='ab' name='Show' {...props} />, container)
  })
const lastPlayed = () => container.querySelector('strong')?.textContent

beforeEach(() => {
  container = document.createElement('div')
  global.fetch = jest.fn(() => Promise.resolve({ ok: true }))
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  delete global.fetch
})

test('the last played file is shown as soon as it is known, and no longer without marks', () => {
  render({})
  expect(lastPlayed()).toBeUndefined()
  render({ playableFileList: files, viewedFileList: [1, 2] })
  expect(lastPlayed()).toBe('Show. Season: 1. Episode: 2.')
  // 7 is a picture
  render({ playableFileList: files, viewedFileList: [1, 2, 3, 7] })
  expect(lastPlayed()).toBe('Show. Season: 1. Episode: 3.')
  render({ playableFileList: files, viewedFileList: [] })
  expect(lastPlayed()).toBeUndefined()
})

test('all marks of a torrent are removed at once', () => {
  render({ playableFileList: files, viewedFileList: [1] })
  const button = Array.from(container.querySelectorAll('button')).find(el => el.textContent === 'RemoveViews')
  act(() => Simulate.click(button))
  expect(JSON.parse(global.fetch.mock.calls[0][1].body)).toEqual({ action: 'rem', hash: 'ab', file_index: -1 })
})

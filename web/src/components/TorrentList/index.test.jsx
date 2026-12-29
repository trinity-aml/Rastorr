import axios from 'axios'
import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'

import TorrentList from './index'

jest.mock('axios')
jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key, values) => (values ? `${key} ${values.number}` : key) }),
}))
jest.mock('components/TorrentCard', () => ({ torrent, resume, onSelect, isSelected }) => (
  <button type='button' data-hash={torrent.hash} aria-pressed={isSelected} onClick={() => onSelect?.(torrent.hash)}>
    {resume?.position}
  </button>
))
jest.mock('components/App/style', () => ({
  TorrentListWrapper: ({ children }) => <div>{children}</div>,
  CenteredGrid: ({ children }) => <div>{children}</div>,
}))
jest.mock('./AddFirstTorrent', () => () => null)
jest.mock('./NoServerConnection', () => () => null)
jest.mock('./style', () => ({
  ListToolbar: ({ children }) => <div>{children}</div>,
  SearchFieldWrapper: ({ children }) => <div>{children}</div>,
}))
jest.mock('utils/MediaBase', () => ({
  useExternalMediaBase: () => null,
  externalLink: link => new URL(link, 'http://host/'),
}))

let container
let onShowAll
const torrents = [
  { hash: 'a', title: 'Alien', category: 'movie', timestamp: 1 },
  { hash: 'b', title: 'Бумер', name: 'Bumer', category: 'movie', timestamp: 3 },
  { hash: 'c', title: 'Songs', category: '', timestamp: 2 },
]
const render = props =>
  act(() => {
    mountComponent(
      <TorrentList torrents={torrents} sortCategory='all' unfinished={[]} onShowAll={onShowAll} {...props} />,
      container,
    )
  })
const shown = () => Array.from(container.querySelectorAll('[data-hash]')).map(({ dataset }) => dataset.hash)
const button = name =>
  Array.from(document.querySelectorAll('button')).find(
    element => element.textContent === name || element.title === name,
  )
const click = name => act(() => Simulate.click(button(name)))
const card = hash => container.querySelector(`[data-hash="${hash}"]`)
const search = value => act(() => Simulate.change(container.querySelector('#torrent-search'), { target: { value } }))

beforeEach(() => {
  localStorage.clear()
  onShowAll = jest.fn()
  axios.post.mockReset()
  axios.post.mockResolvedValue({})
  container = document.createElement('div')
  document.body.appendChild(container)
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
})

test('the list says which category it shows, and that nothing fits', () => {
  render({ sortCategory: 'movie', unfinished: [{ torrent: torrents[0], position: 60 }] })
  expect(shown()).toEqual(['b', 'a'])
  expect(card('a').textContent).toBe('60')
  const chip = container.querySelector('.MuiChip-root')
  expect(chip.textContent).toBe('Movies')
  act(() => Simulate.click(chip.querySelector('.MuiChip-deleteIcon')))
  expect(onShowAll).toHaveBeenCalled()
  render({ sortCategory: '' })
  expect(container.querySelector('.MuiChip-root').textContent).toBe('Uncategorized')
  search('alien')
  expect(shown()).toEqual([])
  expect(container.textContent).toContain('NothingFound')
})

test('several torrents are dropped or deleted together', () => {
  render()
  click('SelectTorrents')
  expect(button('Drop').disabled).toBe(true)
  act(() => Simulate.click(card('a')))
  act(() => Simulate.click(card('c')))
  act(() => Simulate.click(card('b')))
  act(() => Simulate.click(card('c')))
  expect(['a', 'b', 'c'].map(hash => card(hash).getAttribute('aria-pressed'))).toEqual(['true', 'true', 'false'])
  expect(container.textContent).toContain('SelectedCount 2')

  click('Delete')
  expect(axios.post).not.toHaveBeenCalled()
  expect(document.querySelector('[role="dialog"]').textContent).toContain('DeleteSelected? 2')
  act(() => Simulate.click(document.querySelector('[role="dialog"]').querySelectorAll('button')[1]))
  expect(axios.post.mock.calls.map(([, body]) => body)).toEqual([
    { action: 'rem', hash: 'b' },
    { action: 'rem', hash: 'a' },
  ])
  // a click opens again what it did before
  expect(button('SelectTorrents')).toBeDefined()

  axios.post.mockClear()
  click('SelectTorrents')
  click('SelectAll')
  // one is gone in the meantime
  render({ torrents: torrents.slice(1) })
  click('Drop')
  expect(axios.post.mock.calls.map(([, body]) => body)).toEqual([
    { action: 'drop', hash: 'b' },
    { action: 'drop', hash: 'c' },
  ])
})

test('the playlist has the torrents that are shown', () => {
  localStorage.setItem('isVlcUsed', 'true')
  localStorage.setItem('isInfuseUsed', 'true')
  render({ sortCategory: '' })
  search(' my songs ')
  click('LibraryPlaylist')
  const links = Array.from(document.querySelectorAll('a[role="menuitem"]')).map(link => link.getAttribute('href'))
  expect(links).toHaveLength(2)
  expect(links[0]).toMatch(/^vlc:\/\/http:.*all\.m3u\?category=uncategorized&search=my\+songs$/)
  expect(links[1]).toMatch(/\/playlistall\/all\.m3u\?category=uncategorized&search=my\+songs$/)
})

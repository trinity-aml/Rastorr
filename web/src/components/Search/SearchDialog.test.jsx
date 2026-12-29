import axios from 'axios'
import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'
import { QueryClient, QueryClientProvider } from 'react-query'

import SearchDialog from './SearchDialog'

jest.mock('axios')
jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key, values) => (values ? `${key} ${values.names}` : key) }),
}))
jest.mock('style/CustomMaterialUiStyles', () => ({
  StyledDialog: ({ children }) => <div>{children}</div>,
  StyledHeader: ({ children }) => <div>{children}</div>,
}))
jest.mock('./style', () => ({ Content: ({ children }) => <div>{children}</div> }))
jest.mock('utils/useOnStandaloneAppOutsideClick', () => () => null)
jest.mock('components/Add/helpers', () => ({
  getMoviePosters: () => Promise.resolve(['http://poster']),
  shortenTitleForPosterSearch: title => title,
}))

let container
let settings
let waiting
const item = (name, hash, seeds) => ({ Title: name, Hash: hash, Magnet: `magnet:${hash}`, Seed: seeds, Size: '1 GiB' })

const render = () =>
  act(async () => {
    mountComponent(
      <QueryClientProvider client={new QueryClient()}>
        <SearchDialog handleClose={() => {}} />
      </QueryClientProvider>,
      container,
    )
  })
const button = name =>
  Array.from(container.querySelectorAll('button')).find(
    element => element.textContent === name || element.getAttribute('aria-label') === name,
  )
const search = async text => {
  act(() => Simulate.change(container.querySelector('input[placeholder]'), { target: { value: text } }))
  await act(async () => Simulate.keyDown(container.querySelector('input[placeholder]'), { key: 'Enter' }))
}
const answer = (index, data) => act(async () => waiting[index].resolve({ data }))
const found = () => Array.from(container.querySelectorAll('.MuiListItemText-primary')).map(el => el.textContent)

beforeEach(() => {
  localStorage.clear()
  waiting = []
  settings = { EnableRutorSearch: true, EnableTorznabSearch: false, TorznabUrls: [{ Host: 'x', Key: 'y' }] }
  axios.post.mockReset()
  axios.post.mockImplementation(url => {
    if (url.endsWith('/settings')) return Promise.resolve({ data: settings })
    return Promise.resolve({ data: [{ hash: 'known' }] })
  })
  axios.get.mockReset()
  axios.get.mockImplementation(
    (url, { signal }) =>
      new Promise((resolve, reject) => {
        waiting.push({ url, signal, resolve })
        signal.addEventListener('abort', () => reject(new Error('canceled')))
      }),
  )
  container = document.createElement('div')
  document.body.appendChild(container)
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
})

test('only the last search counts, with the most seeds first', async () => {
  await render()
  await search('old')
  await search('new')
  // Torznab is off, though it has trackers
  expect(waiting.map(({ url }) => new URL(url, 'http://host/').pathname)).toEqual(['/search', '/search'])
  expect(waiting.map(({ signal }) => signal.aborted)).toEqual([true, false])
  await answer(1, [item('Few', 'few', 1), item('Known', 'known', 5), item('Many', 'many', 9)])
  expect(found()).toEqual(['Many', 'Known', 'Few'])
  expect(container.textContent).not.toContain('Torznab.SearchFailed')

  // what is in the list already is not added again
  axios.post.mockClear()
  act(() => Simulate.click(container.querySelectorAll('.MuiListItem-button')[1]))
  expect(axios.post).not.toHaveBeenCalled()
  expect(button('TorrentAdded').disabled).toBe(true)
  await act(async () => Simulate.click(container.querySelectorAll('.MuiListItem-button')[0]))
  expect(axios.post.mock.calls[0][1]).toEqual({
    action: 'add',
    link: 'magnet:many',
    title: 'Many',
    save_to_db: true,
    poster: 'http://poster',
  })
})

test('without any source there is a hint', async () => {
  settings = { EnableRutorSearch: false, EnableTorznabSearch: false }
  await render()
  expect(container.textContent).toContain('Torznab.NoSources')
  await search('film')
  expect(axios.get).not.toHaveBeenCalled()
})

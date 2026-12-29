import { act, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'

import { RUTOR } from '~/lib/rutor'
import { forgetTmdb } from '~/lib/tmdb'
import { actions, FILM, newClient, show, t, usualServer } from '~/test/tools'
import { Search } from './Search'

const result = (title: string, hash: string, others = {}) => ({
  Title: title,
  Size: '1 GB',
  Seed: 1,
  Peer: 1,
  Magnet: `magnet:?xt=urn:btih:${hash.repeat(40)}`,
  ...others,
})
const settings = {
  EnableRutorSearch: true,
  EnableJacRedSearch: true,
  EnableTorznabSearch: true,
  TorznabUrls: [{ Host: 'http://one', Key: 'k', Name: 'Jackett' }],
}
const FOUND = {
  '/settings': settings,
  '/search': [result('Metropolis A', 'f', { Seed: 5 }), result('Metropolis B', 'b', { Seed: 9 })],
  '/torznab/search': [result('Metropolis B', 'b', { Seed: 9 }), result('Metropolis C', 'c', { Size: '9 GB' })],
  '/jacred/search': new Error('gone'),
}
const titles = () => [...document.querySelectorAll('.found-title')].map(({ textContent }) => textContent)

beforeEach(() => {
  forgetTmdb()
  window.location.hash = ''
})

test('all trackers are asked at once, the same torrents are joined, and it says who did not answer', async () => {
  usualServer(FOUND)
  show(<Search query='metropolis' />)
  await waitFor(() => expect(titles()).toEqual(['Metropolis B', 'Metropolis A', 'Metropolis C']))
  expect(screen.getByText(t('Torznab.NoAnswer', { names: 'JacRed' }))).toBeTruthy()
  expect(screen.getByText(t('FoundCount', { number: 3 }))).toBeTruthy()
  // this one is in the library
  const there = await screen.findByRole('link', { name: `Metropolis A: ${t('TorrentAdded')}` })
  expect(there.getAttribute('href')).toBe(`#/torrent/${FILM.hash}`)
})

test('the order can be changed and turned round, and is remembered', async () => {
  usualServer(FOUND)
  show(<Search query='metropolis' />)
  await waitFor(() => expect(titles()).toHaveLength(3))
  await userEvent.selectOptions(screen.getByLabelText(t('Torznab.SortBy')), 'size')
  expect(titles()[0]).toBe('Metropolis C')
  await userEvent.click(screen.getByRole('button', { name: t('Torznab.SortDescending') }))
  expect(titles()[2]).toBe('Metropolis C')
  expect(localStorage.getItem('searchSort')).toBe('"size"')
})

test('one tracker is asked with its own categories, and for more of them', async () => {
  const page = Array.from({ length: 100 }, (_, index) =>
    result(`Film ${index}`, '', { Magnet: `http://film/${index}` }),
  )
  const requests = usualServer({
    ...FOUND,
    '/torznab/caps': { categories: [{ id: '2000', name: 'Movies', subcategories: [{ id: '2040', name: 'HD' }] }] },
    '/torznab/search': (_: object, url: URL) => (url.searchParams.get('offset') === '100' ? [page[0]] : page),
  })
  show(<Search query='metropolis' />)
  await userEvent.click(await screen.findByRole('button', { name: 'Jackett' }))
  const category = await screen.findByLabelText(t('Category'))
  await within(category).findByRole('option', { name: '– HD' })
  await userEvent.selectOptions(category, '2040')
  await waitFor(() => expect(titles()).toHaveLength(100))
  const asked = () => requests.filter(({ path }) => path === '/torznab/search').pop()?.query
  expect(asked()).toMatchObject({ query: 'metropolis', index: '0', cat: '2040' })
  await userEvent.click(screen.getByRole('button', { name: t('Torznab.LoadMore') }))
  await waitFor(() => expect(asked()).toMatchObject({ offset: '100' }))
  await userEvent.click(screen.getByRole('button', { name: t('AllTrackers') }))
})

test('a result is added with a poster', async () => {
  const requests = usualServer({
    ...FOUND,
    '/tmdb/settings': { APIKey: 'key', APIURL: window.location.origin, ImageURL: 'http://images' },
    '/3/search/multi': { results: [{ poster_path: '/1.jpg' }] },
  })
  show(<Search query='metropolis' />)
  await userEvent.click(await screen.findByRole('button', { name: `Metropolis C: ${t('Add')}` }))
  expect(await screen.findByRole('link', { name: `Metropolis C: ${t('TorrentAdded')}` })).toBeTruthy()
  expect(actions(requests, '/torrents')).toEqual([
    {
      action: 'add',
      link: `magnet:?xt=urn:btih:${'c'.repeat(40)}`,
      title: 'Metropolis C',
      save_to_db: true,
      poster: 'http://images/t/p/w300/1.jpg',
    },
  ])
})

test('a search has an address of its own', async () => {
  usualServer(FOUND)
  show(<Search />)
  await userEvent.type(await screen.findByLabelText(t('Torznab.SearchMoviesShows')), 'der general{Enter}')
  expect(window.location.hash).toBe('#/search/der%20general')
})

test('without a tracker it leads to the settings', async () => {
  usualServer()
  show(<Search query='metropolis' />)
  expect(await screen.findByText(t('Torznab.NoSources'))).toBeTruthy()
  expect(screen.getByRole('link', { name: t('SettingsDialog.Settings') }).getAttribute('href')).toBe(
    '#/settings/search',
  )
})

const rutorIs = (status: object) => ({
  enabled: true,
  loading: false,
  torrents: 0,
  complete: false,
  updated: null,
  error: '',
  ...status,
})

test('it says that the list of RuTor is loading, and searches again when it is there', async () => {
  let isReady = false
  const requests = usualServer({
    '/settings': { EnableRutorSearch: true, EnableJacRedSearch: true },
    '/rutor/status': () => rutorIs(isReady ? { torrents: 5, complete: true } : { loading: true }),
    '/search': () => (isReady ? [result('Metropolis A', 'a')] : []),
    '/jacred/search': [result('Metropolis B', 'b')],
  })
  const client = newClient()
  show(<Search query='metropolis' />, client)
  expect(await screen.findByText(t('RutorLoading'))).toBeTruthy()
  await waitFor(() => expect(titles()).toEqual(['Metropolis B']))
  isReady = true
  await act(() => client.invalidateQueries({ queryKey: RUTOR }))
  // what is there does not vanish meanwhile
  expect(titles()).toContain('Metropolis B')
  await waitFor(() => expect(titles()).toHaveLength(2))
  expect(screen.queryByText(t('RutorLoading'))).toBeNull()
  expect(requests.filter(({ path }) => path === '/search')).toHaveLength(2)
})

test('it says why RuTor cannot be searched instead of that nothing was found', async () => {
  const status = rutorIs({ error: '404 Not Found' })
  const server = { '/rutor/status': status, '/search': [], '/jacred/search': [] }
  usualServer({ ...server, '/settings': { EnableRutorSearch: true } })
  const { unmount } = show(<Search query='metropolis' />)
  expect(await screen.findByText(t('RutorUnavailable', { error: '404 Not Found' }))).toBeTruthy()
  await waitFor(() => expect(document.querySelector('.spinner')).toBeNull())
  expect(screen.queryByText(t('Torznab.NoResultsFound'))).toBeNull()
  unmount()

  // others were asked too, and have nothing
  usualServer({ ...server, '/settings': { EnableRutorSearch: true, EnableJacRedSearch: true } })
  show(<Search query='metropolis' />)
  expect(await screen.findByText(t('Torznab.NoResultsFound'))).toBeTruthy()
  expect(screen.getByText(t('RutorUnavailable', { error: '404 Not Found' }))).toBeTruthy()
})

test('nobody asks for the list of RuTor if it is switched off', async () => {
  const requests = usualServer({ '/settings': { EnableJacRedSearch: true }, '/jacred/search': [] })
  show(<Search query='metropolis' />)
  expect(await screen.findByText(t('Torznab.NoResultsFound'))).toBeTruthy()
  expect(requests.some(({ path }) => path === '/rutor/status')).toBe(false)
})

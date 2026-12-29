import { mergeResults, MOVIES, searchTorrents, type Results } from './torrentSearch'
import { mockServer, type Request } from '~/test/tools'

const HASH = 'a'.repeat(40)
const all = { torznab: true, rutor: true, jacred: true }
let answers: Record<string, unknown>
let requests: Request[]
const asked = () => requests.map(({ path, query }) => [path, query])
const titles = ({ results }: Results) => results.map(({ Title }) => Title)

beforeEach(() => {
  answers = {
    '/torznab/search': [
      {
        Title: 'Film 1080p',
        Seed: 9,
        Tracker: 'Jackett',
        Link: 'http://x/1',
        Magnet: `magnet:?xt=urn:btih:${HASH}&dn=x`,
      },
      { Title: 'Only a link', Seed: 1, Tracker: 'Jackett', Link: 'http://x/2' },
    ],
    '/search': [
      { Title: 'Фильм', Seed: 4, Tracker: 'RuTor', Hash: HASH.toUpperCase(), Categories: 'CartoonMovie' },
      { Title: 'Сериал', Seed: 2, Tracker: 'RuTor', Hash: 'b'.repeat(40), Categories: 'Series' },
    ],
    '/jacred/search': [{ Title: 'Film', Seed: 5, Tracker: 'kinozal', Hash: HASH }],
  }
  requests = mockServer(answers)
})

test('all sources are asked at once and a torrent is shown once', async () => {
  const found = await searchTorrents({ query: 'film', source: 'all', enabled: all })
  expect(titles(found)).toEqual(['Film 1080p', 'Only a link', 'Сериал'])
  expect(found.results[0]).toMatchObject({ Seed: 9, trackers: ['Jackett', 'RuTor', 'kinozal'] })
  expect(found.failed).toEqual([])
  expect(asked()).toEqual([
    ['/torznab/search', { query: 'film' }],
    ['/search', { query: 'film' }],
    ['/jacred/search', { query: 'film' }],
  ])
})

test('what is switched off is not asked, and a category leaves out what does not fit', async () => {
  const enabled = { torznab: true, rutor: true, jacred: false }
  const found = await searchTorrents({ query: 'film', source: 'all', enabled, category: MOVIES })
  expect(titles(found)).toEqual(['Film 1080p', 'Only a link'])
  expect(found.results[0].trackers).toEqual(['Jackett', 'RuTor'])
  expect(requests).toHaveLength(2)
  // music
  answers['/torznab/search'] = null
  expect(titles(await searchTorrents({ query: 'x', source: 'all', enabled, category: '3000' }))).toEqual([])
})

test('a source that does not answer is named, and it is an error if none does', async () => {
  answers['/search'] = new Error('no tracker')
  const found = await searchTorrents({ query: 'film', source: 'all', enabled: all })
  expect(found.failed).toEqual(['RuTor'])
  expect(titles(found)).toEqual(['Film 1080p', 'Only a link'])
  const enabled = { torznab: false, rutor: true, jacred: false }
  await expect(searchTorrents({ query: 'film', source: 'all', enabled })).rejects.toThrow('no tracker')
})

test('one tracker has pages', async () => {
  const first = await searchTorrents({ query: 'film', source: 3, enabled: all, category: '', limit: 2 })
  expect(first.hasMore).toBe(true)
  answers['/torznab/search'] = (answers['/torznab/search'] as unknown[]).slice(1)
  const second = await searchTorrents({ query: 'film', source: 3, enabled: all, category: '', limit: 2, offset: 2 })
  expect(second.hasMore).toBe(false)
  expect(asked()[1]).toEqual(['/torznab/search', { query: 'film', cat: '', index: '3', offset: '2', limit: '2' }])
  expect(mergeResults([first.results, second.results])).toHaveLength(2)
})

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import { adding, deleting } from '~/features/library/actions'
import { request } from '~/features/play/play'
import { SPAN } from '~/lib/speedHistory'
import { forgetTmdb } from '~/lib/tmdb'
import { actions, FILM, pretendToBe, pretendToCopy, pretendToPlay, SERIES, show, t, usualServer } from '~/test/tools'
import { verdictOf } from './Loading'
import { SpeedChart } from './SpeedChart'
import { TorrentPage } from './TorrentPage'

const files = () => [...document.querySelectorAll('.file-name')].map(({ textContent }) => textContent)

beforeEach(() => {
  pretendToPlay()
  window.location.hash = ''
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  request.set(null)
  adding.set(null)
  deleting.set(null)
})

test('tells about the torrent, and its buttons do what they say', async () => {
  const requests = usualServer({ '/viewed': [{ hash: SERIES.hash, file_index: 2, timecode: 0 }] })
  show(<TorrentPage hash={SERIES.hash} />)
  expect((await screen.findByRole('heading', { level: 1 })).textContent).toBe('Pioneer One')
  const head = within(screen.getByRole('banner'))
  expect(head.getByText('Pioneer.One.S01.720p')).toBeTruthy()
  expect(head.getByText(/720p · 3.* · .* · /)).toBeTruthy()
  expect(await head.findByText(new RegExp(`${t('LatestFilePlayed')} S01E02`))).toBeTruthy()

  await userEvent.click(head.getByRole('button', { name: t('Play') }))
  expect(request.get()?.torrent.hash).toBe(SERIES.hash)

  await userEvent.click(head.getByRole('button', { name: t('Playlist') }))
  const links = screen.getAllByRole('menuitem').map(item => item.getAttribute('href'))
  expect(links[0]).toMatch(/\/stream\/Pioneer\.One\.S01\.720p\.m3u\?link=a+&m3u$/)
  expect(links[1]).toBe(`${links[0]}&fromlast`)
  await userEvent.keyboard('{Escape}')

  const choose = async (name: string) => {
    await userEvent.click(head.getByRole('button', { name: t('Actions') }))
    await userEvent.click(screen.getByRole('menuitem', { name }))
  }
  await choose(t('RemoveViews'))
  expect(actions(requests, '/viewed')).toEqual([{ action: 'rem', hash: SERIES.hash, file_index: -1 }])
  await choose(t('DropTorrent'))
  expect(actions(requests, '/torrents')).toEqual([{ action: 'drop', hash: SERIES.hash }])
  await choose(t('Edit'))
  expect(adding.get()?.torrent?.hash).toBe(SERIES.hash)
  await choose(t('Delete'))
  expect(deleting.get()).toEqual([SERIES.hash])
})

test('the magnet link is copied', async () => {
  usualServer()
  const write = pretendToCopy()
  show(<TorrentPage hash={FILM.hash} />)
  await userEvent.click(await screen.findByRole('button', { name: t('Actions') }))
  fireEvent.click(screen.getByRole('menuitem', { name: t('CopyHash') }))
  await waitFor(() => expect(write).toHaveBeenCalledWith(expect.stringMatching(/^magnet:\?xt=urn:btih:f+/)))
})

test('it goes on with what was not watched to the end', async () => {
  usualServer({ '/viewed': [{ hash: SERIES.hash, file_index: 2, timecode: 65 }] })
  show(<TorrentPage hash={SERIES.hash} />)
  await userEvent.click(await screen.findByRole('button', { name: `S01E02 · ${t('ContinueFrom', { time: '1:05' })}` }))
  expect(request.get()).toMatchObject({ file: { id: 2 }, isResumed: true })
})

test('the files: play, mark as viewed, look for one, only what is new', async () => {
  const requests = usualServer({ '/viewed': [{ hash: SERIES.hash, file_index: 1, timecode: 0 }] })
  const many = { ...SERIES, file_stats: [1, 2, 3, 4, 5, 6].map(id => ({ id, path: `S01E0${id}.mp4`, length: 1024 })) }
  usualServer({ '/torrents': [many], '/viewed': [{ hash: SERIES.hash, file_index: 1, timecode: 0 }] })
  expect(requests).toEqual([])
  const { unmount } = show(<TorrentPage hash={SERIES.hash} />)
  await waitFor(() => expect(files()).toHaveLength(6))
  await userEvent.click(screen.getByRole('switch', { name: t('NotViewedYet') }))
  expect(files()).toHaveLength(5)
  await userEvent.type(screen.getByLabelText(t('FilterFiles')), 'e04')
  expect(files()).toHaveLength(1)
  await userEvent.click(within(document.querySelector<HTMLElement>('.files')!).getByRole('button', { name: /: Play$/ }))
  expect(request.get()?.file?.id).toBe(4)
  unmount()

  const more = usualServer({ '/viewed': [{ hash: SERIES.hash, file_index: 1, timecode: 0 }] })
  show(<TorrentPage hash={SERIES.hash} />)
  await screen.findByRole('button', { pressed: true })
  const marks = screen.getAllByRole('button', { pressed: false })
  await userEvent.click(marks[0])
  await userEvent.click(await screen.findByRole('button', { pressed: true }))
  expect(actions(more, '/viewed')).toEqual([
    { action: 'set', hash: SERIES.hash, file_index: 2, timecode: 0 },
    { action: 'rem', hash: SERIES.hash, file_index: 1 },
  ])
})

test('several seasons are chosen from, beginning with the one that is watched', async () => {
  const names = ['S01E01', 'S01E02', 'S02E01', 'S02E02', 'Bonus']
  const list = names.map((path, id) => ({ id, path: `${path}.mp4`, length: 1 }))
  usualServer({
    '/torrents': [{ ...SERIES, file_stats: list }],
    '/viewed': [{ hash: SERIES.hash, file_index: 2, timecode: 0 }],
  })
  show(<TorrentPage hash={SERIES.hash} />)
  const seasons = within(await screen.findByRole('group', { name: t('SelectSeason') }))
  await waitFor(() => expect(seasons.getByRole('button', { pressed: true }).textContent).toBe(`${t('Season')} 2`))
  await userEvent.click(seasons.getByRole('button', { name: `${t('Season')} 1` }))
  const shown = () => [...document.querySelectorAll<HTMLElement>('.file-text')].map(({ title }) => title)
  expect(shown()).toEqual(['S01E01.mp4', 'S01E02.mp4'])
  await userEvent.click(seasons.getByRole('button', { name: t('Other') }))
  expect(shown()).toEqual(['Bonus.mp4'])
})

test('the menu of a file: other players, preload, links and playlists from here on', async () => {
  pretendToBe('windows')
  localStorage.setItem('isVlcUsed', 'true')
  const requests = usualServer({ '/stream': '' })
  show(<TorrentPage hash={SERIES.hash} />)
  const open = async (number: number) => {
    const menus = await within(document.querySelector<HTMLElement>('.files')!).findAllByRole('button', {
      name: new RegExp(`: ${t('Actions')}$`),
    })
    await userEvent.click(menus[number])
  }
  await screen.findByRole('heading', { level: 1 })
  await open(1)
  const link = (name: string) => screen.getByRole('menuitem', { name }).getAttribute('href')
  expect(link(t('OpenIn', { name: 'VLC' }))).toMatch(/^vlc:\/\/http.*S01E02\.mp4/)
  expect(link(t('PlayFromHereIn', { name: 'VLC' }))).toMatch(/^vlc:\/\/http.*index=2&m3u$/)
  expect(link(t('PlaylistFromHere'))).toMatch(/index=2&m3u$/)
  expect(link(t('OpenLink'))).toMatch(/S01E02\.mp4\?link=a+&index=2&play$/)
  await userEvent.click(screen.getByRole('menuitem', { name: t('Preload') }))
  expect(requests.find(({ path }) => path === '/stream')?.query).toEqual({ link: SERIES.hash, index: '2', preload: '' })
  await open(2)
  // there is nothing after the last one
  expect(screen.queryByRole('menuitem', { name: t('PlaylistFromHere') })).toBeNull()
})

test('ffprobe tells what is in a file', async () => {
  usualServer({
    '/ffp/status': { available: true },
    [`/ffp/${FILM.hash}/1`]: {
      format: { format_long_name: 'Matroska', duration: '60', bit_rate: '4000000' },
      streams: [{ codec_type: 'video', codec_name: 'hevc', width: 1920, height: 1080 }],
    },
  })
  show(<TorrentPage hash={FILM.hash} />)
  await userEvent.click(await screen.findByRole('button', { name: new RegExp(`: ${t('Info')}$`) }))
  const dialog = within(await screen.findByRole('dialog', { name: 'Metropolis.mp4' }))
  expect(await dialog.findByText(/1920/)).toBeTruthy()
})

test('all files are a tree that opens and closes', async () => {
  usualServer()
  show(<TorrentPage hash={SERIES.hash} tab='all' />)
  await screen.findByText(new RegExp(t('FilesCount', { number: 4 })))
  await userEvent.click(screen.getByRole('button', { name: t('CollapseAll') }))
  expect(screen.queryByText('readme.txt')).toBeNull()
  await userEvent.click(screen.getByRole('button', { name: /Pioneer One \(4\)/ }))
  expect(screen.getByText('readme.txt')).toBeTruthy()
  await userEvent.click(screen.getByRole('button', { name: `readme.txt: ${t('Actions')}` }))
  const link = screen.getByRole('menuitem', { name: t('Download') })
  expect(link.getAttribute('download')).toBe('readme.txt')
  expect(link.getAttribute('href')).toMatch(/\/stream\/readme\.txt\?link=a+&index=4/)
  expect(screen.getByRole('menuitem', { name: t('CopyPath') })).toBeTruthy()
})

test('the cache: how full it is, its pieces, and whether the speed is enough', async () => {
  usualServer({
    '/torrents': [{ ...FILM, stat: 3, download_speed: 1_000_000, bit_rate: '4000000' }],
    '/cache': {
      Capacity: 64 * 1024 ** 2,
      Filled: 32 * 1024 ** 2,
      PiecesCount: 100,
      PiecesLength: 1024 ** 2,
      Pieces: { 1: { Id: 1, Length: 1024 ** 2, Size: 1024 ** 2, Completed: true, Priority: 0 } },
      Readers: [{ Start: 0, End: 10, Reader: 1 }],
      Torrent: FILM,
    },
  })
  show(<TorrentPage hash={FILM.hash} tab='cache' />)
  await waitFor(() =>
    expect(screen.getByRole('progressbar', { name: t('Cache') }).getAttribute('aria-valuenow')).toBe('50'),
  )
  expect(screen.getByText(new RegExp(`${t('PiecesCount')}: 100`))).toBeTruthy()
  expect(screen.getByRole('heading', { name: t('SpeedEnough') })).toBeTruthy()
  expect(screen.getByRole('heading', { name: new RegExp(t('BufferAhead')) })).toBeTruthy()
  await userEvent.click(screen.getByRole('switch', { name: t('AllPieces') }))
  await userEvent.click(screen.getByRole('switch', { name: t('DebugMode') }))
  expect(localStorage.getItem('isWholeCacheShown')).toBe('true')
  expect(localStorage.getItem('isSnakeDebugMode')).toBe('true')
})

test('the letters of the pieces are explained, and the whole cache opens in a window of its own', async () => {
  usualServer({
    '/torrents': [{ ...FILM, stat: 3, download_speed: 1_000_000, torrent_size: 3 * 1024 ** 3 }],
    '/cache': { Capacity: 64 * 1024 ** 2, PiecesCount: 100, PiecesLength: 1024 ** 2, Pieces: {}, Readers: [] },
  })
  show(<TorrentPage hash={FILM.hash} tab='cache' />)
  await screen.findByText(new RegExp(`${t('PiecesCount')}: 100`))
  expect(screen.queryByText(t('PriorityA'))).toBeNull()
  await userEvent.click(screen.getByRole('switch', { name: t('DebugMode') }))
  for (const letter of ['A', 'N', 'R', 'H']) {
    expect(screen.getByText(t(`Priority${letter}`)).textContent).toBe(`${letter}${t(`Priority${letter}`)}`)
  }

  await userEvent.click(screen.getByRole('button', { name: t('CacheInWindow') }))
  const window = within(screen.getByRole('dialog', { name: t('DetailedCacheView.header') }))
  expect(window.getByRole('img', { name: t('Cache') })).toBeTruthy()
  expect(window.getByText(t('PiecesCount')).textContent).toContain('100')
  expect(window.getByText(t('PriorityA'))).toBeTruthy()
  // the map of the page stays as it was
  expect(localStorage.getItem('isWholeCacheShown')).not.toBe('true')
  await userEvent.click(window.getByRole('button', { name: t('Close') }))
  expect(screen.queryByRole('dialog')).toBeNull()
})

const TMDB = {
  '/tmdb/settings': {
    APIKey: 'key',
    APIURL: 'https://proxy.example/3/search/multi',
    ImageURL: 'https://pictures.example',
  },
  '/3/search/multi': {
    results: [
      { id: 19, media_type: 'movie', title: 'Metropolis', original_title: 'Metropolis', release_date: '1927-02-06' },
    ],
  },
  '/3/movie/19': {
    id: 19,
    title: 'Metropolis',
    overview: 'A city of the future.',
    vote_average: 8.14,
    vote_count: 2900,
    genres: [{ name: 'Drama' }],
    release_date: '1927-02-06',
    runtime: 153,
    backdrop_path: '/b.jpg',
    imdb_id: 'tt0017136',
    production_countries: [{ iso_3166_1: 'DE' }],
    credits: {
      cast: [{ name: 'Brigitte Helm', character: 'Maria', profile_path: '/p.jpg' }],
      crew: [{ name: 'Fritz Lang', job: 'Director' }],
    },
  },
}

test('what TMDB knows about the film is told on its page', async () => {
  forgetTmdb()
  const both = { ...FILM, title: 'Метрополис / Metropolis (1927) 1080p' }
  const requests = usualServer({ ...TMDB, '/torrents': [both] })
  show(<TorrentPage hash={FILM.hash} />)
  expect(await screen.findByText('A city of the future.')).toBeTruthy()
  const head = within(screen.getByRole('banner'))
  expect(head.getByRole('heading', { level: 1 }).textContent).toBe('Metropolis')
  expect(head.getByText(/8[.,]1/)).toBeTruthy()
  expect(head.getByText(/Drama · 1927/).textContent).toContain(t('HoursLong', { hours: 2 }))
  expect(head.getByText('Fritz Lang')).toBeTruthy()
  // a picture that is not there leaves no hole
  const picture = document.querySelector('.film-back img')!
  expect(picture.getAttribute('src')).toBe('https://pictures.example/t/p/w1280/b.jpg')
  fireEvent.error(picture)
  expect(document.querySelector('.film-back')).toBeNull()

  expect(within(screen.getByRole('region', { name: t('Actors') })).getByText('Maria')).toBeTruthy()
  const about = within(screen.getByRole('region', { name: t('AboutFilm') }))
  expect(about.getByRole('link', { name: 'IMDb' }).getAttribute('href')).toBe('https://www.imdb.com/title/tt0017136/')
  expect(about.getByText(t('TmdbNotice'))).toBeTruthy()
  expect(requests.find(({ path }) => path === '/3/search/multi')?.query).toMatchObject({
    api_key: 'key',
    query: 'Метрополис',
  })
  // the files are still the first thing below
  expect(files()).toHaveLength(1)
  forgetTmdb()
})

test('nobody is asked about films without a key', async () => {
  forgetTmdb()
  const requests = usualServer({ ...TMDB, '/tmdb/settings': {} })
  show(<TorrentPage hash={FILM.hash} />)
  await screen.findByRole('heading', { level: 1 })
  await waitFor(() => expect(requests.some(({ path }) => path === '/tmdb/settings')).toBe(true))
  expect(requests.some(({ path }) => path.startsWith('/3/'))).toBe(false)
  expect(screen.queryByRole('region', { name: t('AboutFilm') })).toBeNull()
  forgetTmdb()
})

test('the tab of the cache does not start a torrent that nobody watches', async () => {
  const requests = usualServer({
    '/torrents': [{ ...FILM, stat: 5 }],
    '/cache': {},
    '/ffp/status': { available: true },
  })
  show(<TorrentPage hash={FILM.hash} tab='cache' />)
  expect(await screen.findByText(t('CacheEmpty'))).toBeTruthy()
  expect(screen.getByRole('button', { name: t('CacheInWindow') }).hasAttribute('disabled')).toBe(true)
  await waitFor(() => expect(requests.filter(({ path }) => path === '/cache').length).toBeGreaterThan(1), {
    timeout: 3000,
  })
  expect(actions(requests, '/torrents')).toEqual([])
  expect(requests.some(({ path }) => path.includes(FILM.hash))).toBe(false)
  // without this the server keeps the torrent
  requests
    .filter(({ path }) => path === '/cache')
    .forEach(({ body }) => expect(body).toEqual({ action: 'get', hash: FILM.hash, peek: true }))
})

test('the speed is called too low only when the film waits for the piece it has come to', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  const hash = 'ab'.repeat(20)
  const pieces: Record<number, object> = { 1: { Id: 1, Length: 10, Size: 10, Completed: true, Priority: 5 } }
  usualServer({
    '/torrents': [{ ...FILM, hash, stat: 3, download_speed: 100_000, bit_rate: '4000000' }],
    '/cache': () => ({
      Capacity: 640,
      PiecesCount: 100,
      PiecesLength: 10,
      Pieces: pieces,
      Readers: [{ Start: 0, End: 10, Reader: 1 }],
    }),
  })
  show(<TorrentPage hash={hash} tab='cache' />)
  await screen.findByRole('heading', { name: t('SpeedChart') })
  // slow, but the piece is there
  await act(async () => void (await vi.advanceTimersByTimeAsync(6000)))
  expect(screen.queryByRole('heading', { name: t('SpeedNotEnough') })).toBeNull()
  // right after a jump it is too early to say so
  delete pieces[1]
  await act(async () => void (await vi.advanceTimersByTimeAsync(1500)))
  expect(screen.queryByRole('heading', { name: t('SpeedNotEnough') })).toBeNull()
  await act(async () => void (await vi.advanceTimersByTimeAsync(4000)))
  expect(screen.getByRole('heading', { name: t('SpeedNotEnough') })).toBeTruthy()
  pieces[1] = { Id: 1, Length: 10, Size: 10, Completed: true, Priority: 5 }
  await act(async () => void (await vi.advanceTimersByTimeAsync(4000)))
  expect(screen.queryByRole('heading', { name: t('SpeedNotEnough') })).toBeNull()
  vi.useRealTimers()
})

test('a player that loads as fast as it can waits for pieces too, and that is no lack of speed', () => {
  const fast = [{ time: 1, down: 1_000_000, up: 0 }]
  const slow = [{ time: 1, down: 100_000, up: 0 }]
  expect(verdictOf(fast, 4_000_000, null, true)).toBe('Enough')
  expect(verdictOf(slow, 4_000_000, null, true)).toBe('NotEnough')
  expect(verdictOf(slow, 4_000_000, { loaded: 5, wanted: 10 }, false)).toBe('')
  expect(verdictOf(slow, 4_000_000, { loaded: 9, wanted: 10 }, false)).toBe('Enough')
  expect(verdictOf(slow, 0, null, true)).toBe('')
})

test('the chart tells the speeds of a moment to a keyboard as well', () => {
  const now = 1_700_000_000_000
  const history = [
    { time: now - SPAN / 2, down: 125_000, up: 0 },
    { time: now, down: 250_000, up: 12_500 },
  ]
  show(<SpeedChart history={history} bitRate={4_000_000} />)
  const chart = screen.getByRole('slider')
  expect(chart.getAttribute('aria-valuetext')).toContain('2')
  act(() => chart.focus())
  for (let times = 0; times < 60; times += 1) fireEvent.keyDown(chart, { key: 'ArrowLeft' })
  expect(chart.getAttribute('aria-valuetext')).toContain(t('SecondsAgo', { number: SPAN / 2000 }))
})

test('a torrent without a list of files is asked for it again and again', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true })
  const requests = usualServer({
    '/torrents': ({ action }: { action: string }) => (action === 'list' ? [{ ...FILM, data: '' }] : null),
  })
  show(<TorrentPage hash={FILM.hash} />)
  expect(await screen.findByText(t('LookingForFiles'))).toBeTruthy()
  await act(async () => void (await vi.advanceTimersByTimeAsync(10_500)))
  expect(actions(requests, '/torrents').length).toBeGreaterThanOrEqual(3)
  vi.useRealTimers()
})

test('a torrent that is not there any more', async () => {
  usualServer()
  show(<TorrentPage hash='gone' />)
  expect(await screen.findByRole('heading', { name: t('TorrentGone') })).toBeTruthy()
  expect(screen.getByRole('link', { name: t('BackToLibrary') }).getAttribute('href')).toBe('#/')
})

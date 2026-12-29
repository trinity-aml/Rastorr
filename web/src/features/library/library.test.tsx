import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import { request } from '~/features/play/play'
import { actions, FILM, named, pretendToBe, pretendToPlay, SERIES, show, t, usualServer } from '~/test/tools'
import { adding, deleting } from './actions'
import { DeleteQuestion } from './DeleteQuestion'
import { query, selection } from './filters'
import { Library } from './Library'

const Page = () => (
  <>
    <Library />
    <DeleteQuestion />
  </>
)
const cards = () => screen.queryAllByRole('article').map(card => within(card).getByRole('heading').textContent)

beforeEach(() => {
  pretendToPlay()
  window.location.hash = ''
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  query.set('')
  selection.set(null)
  adding.set(null)
  deleting.set(null)
  request.set(null)
})

test('a card says what is in the torrent and how it is going', async () => {
  usualServer()
  show(<Page />)
  const series = (await screen.findByRole('heading', { name: 'Pioneer One' })).closest('article')!
  expect(series.textContent).toContain('720p')
  expect(series.textContent).toContain('3 / 9 · 2')
  expect(within(series).getByTitle(t('TorrentWorking')).textContent).toMatch(/8/)
  const film = screen.getByRole('heading', { name: 'Metropolis' }).closest('article')!
  expect(film.textContent).toContain('1927 · 1080p')
  expect(within(film).queryByTitle(t('TorrentWorking'))).toBeNull()
  expect(within(film).getByRole('link', { name: 'Metropolis' }).getAttribute('href')).toBe(`#/torrent/${FILM.hash}`)
})

test('the newest is first, or the names are in order, which is remembered', async () => {
  usualServer({ '/torrents': [SERIES, FILM, { ...FILM, hash: 'b', title: 'Aelita', name: '', timestamp: 5 }] })
  const { unmount } = show(<Page />)
  await waitFor(() => expect(cards()).toEqual(['Metropolis', 'Pioneer One', 'Aelita']))
  await userEvent.click(screen.getByRole('button', { name: t('SortedByDate') }))
  expect(cards()).toEqual(['Aelita', 'Metropolis', 'Pioneer One'])
  unmount()
  show(<Page />)
  await waitFor(() => expect(cards()).toEqual(['Aelita', 'Metropolis', 'Pioneer One']))
})

test('the search looks at titles and names, and goes on at the trackers', async () => {
  usualServer()
  show(<Page />)
  const field = await screen.findByLabelText(t('FindAnywhere'))
  await userEvent.type(field, 'one.s01')
  expect(cards()).toEqual(['Pioneer One'])
  await userEvent.clear(field)
  await userEvent.type(field, 'nosferatu')
  expect(cards()).toEqual([])
  expect(screen.getByText(t('NothingFound'))).toBeTruthy()
  await userEvent.type(field, '{Enter}')
  expect(window.location.hash).toBe('#/search/nosferatu')
})

test('a category can be chosen, and the choice is remembered', async () => {
  usualServer({ '/torrents': [SERIES, FILM, { ...FILM, hash: 'b', title: 'Odd', name: '', category: 'horror' }] })
  const { unmount } = show(<Page />)
  const chips = await screen.findByRole('group', { name: t('Category') })
  expect(
    within(chips)
      .getAllByRole('button')
      .map(chip => chip.textContent),
  ).toEqual([
    `${t('All')}3`,
    `${t('Movies')}1`,
    `${t('Series')}1`,
    `${t('Music')}0`,
    `${t('Other')}0`,
    'Horror1',
    `${t('Uncategorized')}0`,
  ])
  await userEvent.click(within(chips).getByRole('button', { name: /horror/i }))
  expect(cards()).toEqual(['Odd'])
  unmount()
  show(<Page />)
  await waitFor(() => expect(cards()).toEqual(['Odd']))
  expect(localStorage.getItem('category')).toBe('"horror"')
})

test('all categories are there also if no torrent has one', async () => {
  usualServer({ '/torrents': [{ ...FILM, category: '' }] })
  show(<Page />)
  const chips = within(await screen.findByRole('group', { name: t('Category') }))
  expect(chips.getAllByRole('button')).toHaveLength(6)
  await userEvent.click(chips.getByRole('button', { name: new RegExp(t('Movies')) }))
  expect(cards()).toEqual([])
  expect(screen.getByText(t('NothingFound'))).toBeTruthy()
  await userEvent.click(chips.getByRole('button', { name: new RegExp(t('Uncategorized')) }))
  expect(cards()).toHaveLength(1)
})

test('a server that does not answer, and a library with nothing in it', async () => {
  usualServer({ '/torrents': new Error('gone') })
  const { unmount } = show(<Page />)
  expect((await screen.findByRole('alert', undefined, { timeout: 3000 })).textContent).toBe(t('NoServer'))
  unmount()
  usualServer({ '/torrents': [] })
  show(<Page />)
  await userEvent.click(await screen.findByRole('button', { name: t('AddNewTorrent') }))
  expect(adding.get()).toEqual({})
})

test('several torrents are selected, dropped, and deleted after a question', async () => {
  const requests = usualServer()
  show(<Page />)
  await userEvent.click(await screen.findByRole('button', { name: t('SelectTorrents') }))
  const bar = () => within(screen.getByRole('toolbar'))
  expect(bar().getByRole<HTMLButtonElement>('button', { name: t('Drop') }).disabled).toBe(true)
  await userEvent.click(screen.getByRole('checkbox', { name: 'Pioneer One' }))
  await userEvent.click(bar().getByRole('button', { name: t('Drop') }))
  expect(actions(requests, '/torrents')).toEqual([{ action: 'drop', hash: SERIES.hash }])

  await userEvent.click(screen.getByRole('button', { name: t('SelectTorrents') }))
  await userEvent.click(bar().getByRole('button', { name: t('SelectAll') }))
  await userEvent.click(bar().getByRole('button', { name: t('Delete') }))
  const question = within(screen.getByRole('dialog', { name: t('DeleteSelected?', { number: 2 }) }))
  expect(actions(requests, '/torrents')).toHaveLength(1)
  await userEvent.click(question.getByRole('button', { name: t('Delete') }))
  expect(actions(requests, '/torrents').slice(1)).toEqual([
    { action: 'rem', hash: FILM.hash },
    { action: 'rem', hash: SERIES.hash },
  ])
  expect(screen.queryByRole('toolbar')).toBeNull()
})

test('what is hidden by the search is not deleted with the rest', async () => {
  usualServer()
  show(<Page />)
  await userEvent.click(await screen.findByRole('button', { name: t('SelectTorrents') }))
  await userEvent.click(screen.getByRole('button', { name: t('SelectAll') }))
  await userEvent.type(screen.getByLabelText(t('FindAnywhere')), 'metro')
  await userEvent.click(within(screen.getByRole('toolbar')).getByRole('button', { name: t('Delete') }))
  expect(deleting.get()).toEqual([FILM.hash])
})

test('the playlist has what the list shows', async () => {
  usualServer()
  show(<Page />)
  await userEvent.type(await screen.findByLabelText(t('FindAnywhere')), 'one')
  await userEvent.click(screen.getByRole('button', { name: named(t('Series')) }))
  await userEvent.click(screen.getByRole('button', { name: t('LibraryPlaylist') }))
  const link = screen.getByRole('menuitem', { name: t('DownloadPlaylist') }).getAttribute('href')
  expect(link).toMatch(/playlistall\/all\.m3u\?category=tv&search=one$/)
})

test('the menu of a card: edit, drop, delete, playlist, and VLC if that is wanted', async () => {
  pretendToBe('windows')
  localStorage.setItem('isVlcUsed', 'true')
  localStorage.setItem('showQuickVlcButton', 'true')
  const requests = usualServer()
  show(<Page />)
  const open = () => userEvent.click(screen.getByRole('button', { name: `Metropolis: ${t('Actions')}` }))
  await screen.findByRole('heading', { name: 'Metropolis' })
  await open()
  expect(screen.getByRole('menuitem', { name: t('OpenIn', { name: 'VLC' }) })).toBeTruthy()
  expect(screen.getByRole('menuitem', { name: t('DownloadPlaylist') }).getAttribute('href')).toMatch(
    /\.m3u\?link=f+&m3u$/,
  )
  await userEvent.click(screen.getByRole('menuitem', { name: t('Edit') }))
  expect(adding.get()?.torrent?.hash).toBe(FILM.hash)
  await open()
  await userEvent.click(screen.getByRole('menuitem', { name: t('Drop') }))
  expect(actions(requests, '/torrents')).toEqual([{ action: 'drop', hash: FILM.hash }])
  await open()
  await userEvent.click(screen.getByRole('menuitem', { name: t('Delete') }))
  await screen.findByRole('dialog', { name: t('DeleteTorrent?') })
  // the first button is the harmless one
  expect(document.activeElement?.textContent).toBe(t('Cancel'))
})

test('there is no button Play where nothing can be played', async () => {
  const mkv = JSON.stringify({ TorrServer: { Files: [{ id: 1, path: 'Metropolis.mkv', length: 1 }] } })
  usualServer({ '/torrents': [{ ...FILM, data: mkv }] })
  const { unmount } = show(<Page />)
  await screen.findByRole('heading', { name: 'Metropolis' })
  expect(screen.queryByRole('button', { name: `Metropolis: ${t('Play')}` })).toBeNull()
  unmount()

  // another program can
  localStorage.setItem('playAction', '"copy"')
  show(<Page />)
  await userEvent.click(await screen.findByRole('button', { name: `Metropolis: ${t('Play')}` }))
  expect(request.get()?.torrent.hash).toBe(FILM.hash)
})

test('GStreamer on the server makes it possible to play an mkv here', async () => {
  const mkv = JSON.stringify({ TorrServer: { Files: [{ id: 1, path: 'Metropolis.mkv', length: 1 }] } })
  usualServer({ '/torrents': [{ ...FILM, data: mkv }], '/gst/settings': { built_in: true } })
  show(<Page />)
  expect(await screen.findByRole('button', { name: `Metropolis: ${t('Play')}` })).toBeTruthy()
})

test('what was not watched to the end goes on, and can be removed from the list', async () => {
  const requests = usualServer({ '/viewed': [{ hash: SERIES.hash, file_index: 2, timecode: 605 }] })
  show(<Page />)
  const list = within(await screen.findByRole('region', { name: t('ContinueWatching') }))
  expect(list.getByText(/S01E02/)).toBeTruthy()
  await userEvent.click(list.getByRole('button', { name: `Pioneer One: ${t('ContinueFrom', { time: '10:05' })}` }))
  expect(request.get()).toMatchObject({ file: { id: 2 }, isResumed: true })
  const card = within(screen.getByRole('heading', { name: 'Pioneer One' }).closest('article')!)
  expect(card.getByRole('button', { name: `Pioneer One: ${t('ContinueFrom', { time: '10:05' })}` })).toBeTruthy()

  await userEvent.click(list.getByRole('button', { name: `Pioneer One: ${t('RemoveFromList')}` }))
  expect(actions(requests, '/viewed')).toEqual([{ action: 'set', hash: SERIES.hash, file_index: 2, timecode: 0 }])
})

test('a poster that cannot be loaded leaves the title', async () => {
  usualServer({ '/torrents': [{ ...FILM, poster: 'http://nowhere/poster.jpg' }] })
  show(<Page />)
  const card = (await screen.findByRole('heading', { name: 'Metropolis' })).closest('article')!
  const link = within(card).getByRole('link')
  act(() => void fireEvent.error(link.querySelector('img')!))
  expect(link.textContent).toBe('Metropolis')
})

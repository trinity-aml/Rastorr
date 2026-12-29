import { act, cleanup, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import type { TorrentFile } from '~/lib/types'
import { FILM, named, pretendToCopy, pretendToPlay, SERIES, show, t, usualServer } from '~/test/tools'
import { Toasts } from '~/ui/toast'
import { play, playing } from './play'
import { PlayHost } from './PlayHost'

const [mkv]: TorrentFile[] = [{ id: 1, path: 'Metropolis.mkv', length: 1 }]
const GST = { '/gst/settings': { built_in: true } }
const probe = `/gst/${FILM.hash}/probe`
const sound = (Index: number, Language: string) => ({ Index, Type: 'audio', Codec: 'ac3', Language })

beforeEach(() => void pretendToPlay())
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  playing.set(null)
})
const start = () =>
  show(
    <>
      <PlayHost />
      <Toasts />
    </>,
  )

test('the only film of a torrent plays at once', async () => {
  usualServer()
  start()
  act(() => play({ torrent: FILM }))
  await waitFor(() => expect(playing.get()?.file.path).toBe('Metropolis.mp4'))
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('one of several episodes is chosen; the next one after the last viewed has the focus', async () => {
  usualServer({ '/viewed': [{ hash: SERIES.hash, file_index: 1, timecode: 0 }] })
  start()
  act(() => play({ torrent: SERIES }))
  const dialog = within(await screen.findByRole('dialog', { name: 'Pioneer One' }))
  // the text file is no film
  const episodes = dialog.getAllByRole('button', { name: /S01E0/ })
  expect(episodes).toHaveLength(3)
  await waitFor(() => expect(within(episodes[0]).getByText(t('Viewed'))).toBeTruthy())
  await userEvent.click(episodes[1])
  await waitFor(() => expect(playing.get()?.file.id).toBe(2))
})

test('the files of a new torrent are waited for', async () => {
  let isKnown = false
  usualServer({ '/torrents': () => (isKnown ? SERIES : { ...FILM, data: '' }) })
  start()
  act(() => play({ torrent: { hash: SERIES.hash, title: 'New' } }))
  expect(await screen.findByText(t('LookingForFiles'))).toBeTruthy()
  isKnown = true
  expect(await screen.findAllByRole('button', { name: /S01E0/ }, { timeout: 3000 })).toHaveLength(3)
})

test('one of several sounds is asked for before a film that the server converts', async () => {
  usualServer({ ...GST, [probe]: { Tracks: [sound(0, 'rus'), sound(1, 'eng')] } })
  start()
  await act(async () => play({ torrent: FILM, file: mkv }))
  const dialog = within(await screen.findByRole('dialog', { name: t('ChooseSound') }))
  await userEvent.click(dialog.getAllByRole('button', { name: named('AC3') })[1])
  expect(playing.get()).toMatchObject({ file: mkv, audio: 1 })
})

test('with one sound, or one that was chosen before, there is no question', async () => {
  const requests = usualServer({ ...GST, [probe]: { Tracks: [sound(0, 'rus')] } })
  start()
  await act(async () => play({ torrent: FILM, file: mkv }))
  await waitFor(() => expect(playing.get()?.audio).toBe(0))
  act(() => playing.set(null))
  requests.length = 0
  localStorage.setItem('watchHistory', JSON.stringify({ [FILM.hash]: { file: 1, time: 1, audio: 2 } }))
  await act(async () => play({ torrent: FILM, file: mkv }))
  await waitFor(() => expect(playing.get()?.audio).toBe(2))
  expect(requests.filter(({ path }) => path === probe)).toEqual([])
})

test('nobody waits for the sounds of a film that GStreamer does not know', async () => {
  usualServer({ ...GST })
  const usual = globalThis.fetch
  let times = 0
  vi.stubGlobal('fetch', (address: string, options?: RequestInit) => {
    if (!address.includes('/probe')) return usual(address, options)
    times += 1
    return Promise.resolve(new Response('unsupported video codec', { status: 502 }))
  })
  start()
  await act(async () => play({ torrent: FILM, file: mkv }))
  await waitFor(() => expect(playing.get()?.file).toBe(mkv))
  expect(times).toBe(1)
})

test('Play does what is chosen in the settings', async () => {
  usualServer()
  const write = pretendToCopy()
  localStorage.setItem('playAction', '"copy"')
  start()
  act(() => play({ torrent: FILM }))
  expect(await screen.findByText(t('Copied'))).toBeTruthy()
  expect(write).toHaveBeenCalledWith(expect.stringMatching(/\/stream\/Metropolis\.mp4\?link=f+&index=1&play$/))
  expect(playing.get()).toBeNull()
})

test('it says so when nothing can be played', async () => {
  usualServer()
  start()
  act(() => play({ torrent: FILM, file: mkv }))
  expect(await screen.findByText(t('PlaybackFailed'))).toBeTruthy()
  expect(playing.get()).toBeNull()
})

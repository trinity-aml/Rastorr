import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import { adding, type Adding } from '~/features/library/actions'
import { forgetTmdb } from '~/lib/posters'
import { readTorrentFile } from '~/lib/torrentSource'
import { actions, FILM, show, t, usualServer } from '~/test/tools'
import { Toasts } from '~/ui/toast'
import { AddDialog } from './AddDialog'
import { useDroppedFiles } from './useDroppedFiles'

const HASH = 'c'.repeat(40)
const MAGNET = `magnet:?xt=urn:btih:${HASH}&dn=Nosferatu.1922.1080p`
const TMDB = {
  '/tmdb/settings': { APIKey: 'key', APIURL: window.location.origin, ImageURL: 'http://images' },
  '/3/search/multi': { results: [{ poster_path: '/1.jpg' }, {}, { poster_path: '/2.jpg' }] },
}
const poster = (number: number) => `http://images/t/p/w300/${number}.jpg`

const onClose = vi.fn()
const open = (wanted: Adding = {}) =>
  show(
    <>
      <AddDialog wanted={wanted} onClose={onClose} />
      <Toasts />
    </>,
  )
const source = () => screen.getByLabelText<HTMLInputElement>(t('AddDialog.TorrentSourceLink'))
const paste = (text: string) => fireEvent.change(source(), { target: { value: text } })
const submit = (name = t('Add')) => screen.getByRole<HTMLButtonElement>('button', { name })

beforeEach(() => {
  onClose.mockClear()
  forgetTmdb()
})
afterEach(() => {
  cleanup()
  adding.set(null)
})

test('a magnet link gets its title, the first poster and a category', async () => {
  const requests = usualServer(TMDB)
  open()
  expect(submit().disabled).toBe(true)
  paste(MAGNET)
  expect(await screen.findByText('Nosferatu.1922.1080p')).toBeTruthy()
  const posters = within(await screen.findByRole('group', { name: t('Posters') }))
  expect(requests.find(({ path }) => path === '/3/search/multi')?.query).toMatchObject({ query: 'Nosferatu' })
  const link = screen.getByLabelText<HTMLInputElement>(t('AddDialog.AddPosterLinkInput'))
  expect(link.value).toBe(poster(1))
  await userEvent.click(posters.getByRole('button', { name: `${t('Poster')} 2` }))
  expect(link.value).toBe(poster(2))
  await userEvent.type(screen.getByLabelText(new RegExp(t('AddDialog.TitleBlank'))), 'Nosferatu')
  await userEvent.selectOptions(screen.getByLabelText(t('AddDialog.CategoryHelperText')), 'movie')
  await userEvent.click(submit())
  expect(actions(requests, '/torrents')).toEqual([
    { action: 'add', link: MAGNET, title: 'Nosferatu', poster: poster(2), category: 'movie', save_to_db: true },
  ])
  expect(onClose).toHaveBeenCalled()
  expect(await screen.findByText(t('Torznab.TorrentAddedSuccessfully'))).toBeTruthy()
})

test('a poster can be left out, and a torrent need not be kept', async () => {
  const requests = usualServer(TMDB)
  open({ source: HASH })
  await userEvent.type(screen.getByLabelText(new RegExp(t('AddDialog.TitleBlank'))), 'Nosferatu')
  await screen.findByRole('group', { name: t('Posters') }, { timeout: 3000 })
  await userEvent.click(screen.getByRole('button', { name: t('NoPoster') }))
  await userEvent.click(screen.getByRole('switch', { name: new RegExp(t('AddDialog.SaveToLibrary')) }))
  await userEvent.click(submit())
  expect(actions(requests, '/torrents')[0]).toMatchObject({ link: HASH, poster: '', save_to_db: false })
})

test.each([HASH, 'https://site/film.torrent', 'torrs://abc'])('%s is a source', async text => {
  usualServer()
  open()
  paste(text)
  expect(submit().disabled).toBe(false)
})

test('says what is wrong with a source, and what is there already', async () => {
  usualServer()
  open()
  paste('no link')
  expect(screen.getByText(t('AddDialog.WrongTorrentSource'))).toBeTruthy()
  expect(submit().disabled).toBe(true)
  paste(FILM.hash.toUpperCase())
  expect(await screen.findByText(t('AddDialog.HashExists'))).toBeTruthy()
  expect(submit().disabled).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: t('Details') }))
  expect(window.location.hash).toBe(`#/torrent/${FILM.hash}`)
})

test('the dialog stays with what was typed in if the server does not want it', async () => {
  usualServer({ '/torrents': ({ action }: { action: string }) => (action === 'list' ? [] : new Error('no such luck')) })
  open({ source: MAGNET })
  await userEvent.click(submit())
  expect(await screen.findByText('no such luck')).toBeTruthy()
  expect(onClose).not.toHaveBeenCalled()
  expect(source().value).toBe(MAGNET)
})

// The smallest file that is a torrent
const torrentFile = (name: string, inside = name) =>
  new File([`d4:infod6:lengthi1e4:name${inside.length}:${inside}12:piece lengthi1e6:pieces0:ee`], `${name}.torrent`)

const hashOf = async (file: File) => (await readTorrentFile(file)).hash

const watchUploads = () => {
  const uploads: FormData[] = []
  const answer = globalThis.fetch
  vi.stubGlobal('fetch', (address: string, options?: RequestInit) => {
    if (options?.body instanceof FormData) uploads.push(options.body)
    return options?.body instanceof FormData ? Promise.resolve(new Response('{}')) : answer(address, options)
  })
  return uploads
}

test('several files are uploaded at once, without those that were taken off', async () => {
  usualServer()
  const uploads = watchUploads()
  open({ files: [torrentFile('One'), torrentFile('Two'), torrentFile('Three')] })
  await userEvent.click(screen.getByRole('button', { name: `Two.torrent: ${t('RemoveFromList')}` }))
  const third = within(screen.getByRole('region', { name: 'Three.torrent' }))
  const title = third.getByLabelText<HTMLInputElement>(new RegExp(t('AddDialog.TitleBlank')))
  expect(title.value).toBe('Three')
  await userEvent.clear(title)
  await userEvent.type(title, 'Drei')
  await userEvent.click(submit(`${t('Add')} (2)`))
  await waitFor(() => expect(onClose).toHaveBeenCalled())
  expect(uploads.map(form => [form.get('title'), form.get('save'), (form.get('file') as File).name])).toEqual([
    ['One', 'true', 'One.torrent'],
    ['Drei', 'true', 'Three.torrent'],
  ])
})

test('a file is called what the torrent says if the title is empty; the poster is looked for by that name too', async () => {
  const requests = usualServer(TMDB)
  const uploads = watchUploads()
  open({ files: [torrentFile('one', 'Nosferatu.1922.1080p')] })
  expect(await screen.findByText('Nosferatu.1922.1080p')).toBeTruthy()
  await screen.findByRole('button', { name: `${t('Poster')} 1` })
  const searches = requests.filter(({ path }) => path === '/3/search/multi')
  expect(searches.map(({ query }) => query.query)).toEqual(['Nosferatu'])
  await userEvent.clear(screen.getByLabelText(new RegExp(t('AddDialog.TitleBlank'))))
  await userEvent.click(submit())
  await waitFor(() => expect(onClose).toHaveBeenCalled())
  expect(uploads.map(form => form.has('title'))).toEqual([false])
})

test('a file that is there already is not added again', async () => {
  const hash = await hashOf(torrentFile('One'))
  usualServer({ '/torrents': [{ ...FILM, hash }] })
  open({ files: [torrentFile('One'), torrentFile('Two')] })
  expect(await screen.findByText(t('AlreadyThere', { number: 1 }))).toBeTruthy()
  expect(screen.queryByRole('region', { name: 'One.torrent' })).toBeNull()
  expect(submit().disabled).toBe(false)
})

test('files are chosen in the dialog, or dropped anywhere in the page', async () => {
  usualServer()
  const { unmount } = open()
  const input = screen.getByLabelText<HTMLInputElement>(t('ChooseTorrentFiles'))
  await userEvent.upload(input, [torrentFile('One')])
  expect(adding.get()?.files?.map(({ name }) => name)).toEqual(['One.torrent'])
  unmount()

  const Page = () => {
    useDroppedFiles()
    return null
  }
  show(<Page />)
  const drop = (files: File[]) => {
    const event = new Event('drop', { bubbles: true, cancelable: true })
    Object.assign(event, { dataTransfer: { types: ['Files'], files } })
    act(() => void document.body.dispatchEvent(event))
    return event
  }
  expect(drop([torrentFile('Two'), new File([''], 'poster.jpg')]).defaultPrevented).toBe(true)
  expect(adding.get()?.files?.map(({ name }) => name)).toEqual(['Two.torrent'])
})

test('title, poster and category of a torrent are changed; its poster stays unless it is changed', async () => {
  const requests = usualServer(TMDB)
  open({ torrent: { ...FILM, poster: 'http://own/poster.jpg', category: 'horror' } })
  await screen.findByRole('group', { name: t('Posters') })
  expect(screen.getByLabelText<HTMLInputElement>(t('AddDialog.AddPosterLinkInput')).value).toBe('http://own/poster.jpg')
  const category = screen.getByLabelText<HTMLSelectElement>(t('AddDialog.CategoryHelperText'))
  expect(category.value).toBe('horror')
  await userEvent.selectOptions(category, 'movie')
  await userEvent.clear(screen.getByLabelText(new RegExp(t('AddDialog.TitleBlank'))))
  await userEvent.click(submit(t('Save')))
  expect(actions(requests, '/torrents')).toEqual([
    { action: 'set', hash: FILM.hash, title: FILM.name, poster: 'http://own/poster.jpg', category: 'movie' },
  ])
})

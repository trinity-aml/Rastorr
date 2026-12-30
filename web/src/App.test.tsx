import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import { App } from './App'
import { adding } from './features/library/actions'
import { FILM, pretendToBe, pretendToPlay, SERIES, show, t, usualServer } from './test/tools'
import { Guard } from './ui/Guard'

const visit = (address: string) =>
  act(async () => {
    window.location.hash = address
    await new Promise(resolve => window.setTimeout(resolve))
  })

beforeEach(() => {
  pretendToPlay()
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {})
})
afterEach(async () => {
  cleanup()
  adding.set(null)
  await visit('')
  window.history.replaceState(null, '', '/')
  vi.restoreAllMocks()
})

test('every view has an address, and the menu says where one is', async () => {
  usualServer()
  show(<App />)
  const menu = within(screen.getByRole('navigation'))
  const here = () => menu.getAllByRole('link', { current: 'page' }).map(({ textContent }) => textContent)
  expect(await screen.findByRole('heading', { name: 'Metropolis' })).toBeTruthy()
  expect(here()).toEqual([t('Library')])
  await waitFor(() => expect(menu.getByTitle(/MatriX\.1/)).toBeTruthy())

  await visit(`#/torrent/${SERIES.hash}`)
  expect(screen.getByRole('heading', { level: 1 }).textContent).toBe('Pioneer One')
  expect(here()).toEqual([t('Library')])
  await visit('#/search')
  expect(here()).toEqual([t('Search')])
  await visit('#/server/about')
  expect(await screen.findByRole('heading', { name: t('About') })).toBeTruthy()
  await visit('#/settings/look')
  expect(await screen.findByLabelText(t('Theme'))).toBeTruthy()
  await visit('#/nonsense')
  expect(here()).toEqual([t('Library')])
})

test('it opens in a browser that lets it remember nothing', async () => {
  usualServer()
  const refuse = () => {
    throw new DOMException('denied', 'SecurityError')
  }
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(refuse)
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(refuse)
  show(<App />)
  expect(await screen.findByRole('heading', { name: 'Metropolis' })).toBeTruthy()
})

test('what is added in the background does not close the next dialog', async () => {
  let finish = () => {}
  usualServer({
    '/torrents': ({ action }: { action?: string }) =>
      action === 'add' ? new Promise<void>(resolve => (finish = resolve)) : [],
  })
  adding.set({ source: 'a'.repeat(40) })
  show(<App />)
  const dialog = () => within(screen.getByRole('dialog'))
  await userEvent.click(dialog().getByRole('button', { name: t('Add') }))
  await userEvent.click(dialog().getByRole('button', { name: t('Cancel') }))
  await userEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: t('Add') }))
  await userEvent.type(dialog().getByLabelText(t('AddDialog.TorrentSourceLink')), 'next')
  await act(async () => finish())
  expect(dialog().getByDisplayValue('next')).toBeTruthy()
})

test('a torrent is deleted from its page, which then is left', async () => {
  const requests = usualServer()
  show(<App />)
  await visit(`#/torrent/${FILM.hash}`)
  await userEvent.click(await screen.findByRole('button', { name: t('Actions') }))
  await userEvent.click(screen.getByRole('menuitem', { name: t('Delete') }))
  await userEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: t('Delete') }))
  expect(requests.some(({ body }) => body.action === 'rem' && body.hash === FILM.hash)).toBe(true)
  expect(window.location.hash).toBe('#/')
})

test('the list is where it was when one comes back to it', async () => {
  usualServer()
  show(<App />)
  await screen.findByRole('heading', { name: 'Metropolis' })
  Object.defineProperty(window, 'scrollY', { configurable: true, value: 700 })
  fireEvent.scroll(window)
  await visit(`#/torrent/${FILM.hash}`)
  expect(window.scrollTo).toHaveBeenLastCalledWith(0, 0)
  await visit('#/')
  expect(window.scrollTo).toHaveBeenLastCalledWith(0, 700)
})

test('opened with a link to a torrent, the page asks to add it', async () => {
  usualServer()
  window.history.replaceState(null, '', `/?torrent=${'c'.repeat(40)}`)
  show(<App />)
  const dialog = within(await screen.findByRole('dialog', { name: t('AddNewTorrent') }))
  expect(dialog.getByLabelText<HTMLInputElement>(t('AddDialog.TorrentSourceLink')).value).toBe('c'.repeat(40))
  // it is asked once
  expect(window.location.search).toBe('')
  await userEvent.click(dialog.getByRole('button', { name: t('Cancel') }))
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a film plays over whatever is open, also while one looks around', async () => {
  usualServer()
  show(<App />)
  await userEvent.click(await screen.findByRole('button', { name: `Metropolis: ${t('Play')}` }))
  const video = await waitFor(() => {
    const found = document.querySelector('video')
    expect(found).toBeTruthy()
    return found
  })
  await visit('#/settings/look')
  expect(document.querySelector('video')).toBe(video)
  await userEvent.click(screen.getByRole('button', { name: t('Close') }))
  expect(document.querySelector('video')).toBeNull()
})

test('an iPhone is told once how to install the page', async () => {
  pretendToBe('iPhone')
  usualServer()
  const { unmount } = show(<App />)
  const guide = within(await screen.findByRole('dialog', { name: t('PWAGuide.Header') }))
  await userEvent.click(guide.getByRole('button', { name: t('OK') }))
  unmount()
  show(<App />)
  await screen.findByRole('heading', { name: 'Metropolis' })
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a fault in one view is told, and the next place is worth another try', () => {
  vi.spyOn(console, 'error').mockImplementation(() => {})
  const Broken = () => {
    throw new Error('Something is broken')
  }
  const { rerender } = show(
    <Guard place='a'>
      <Broken />
    </Guard>,
  )
  expect(screen.getByRole('alert').textContent).toContain('Something is broken')
  rerender(<Guard place='b'>fine</Guard>)
  expect(screen.getByText('fine')).toBeTruthy()
})

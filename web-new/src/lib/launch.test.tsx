import { act, cleanup, renderHook } from '@testing-library/react'

import { linkInAddress, useLaunch } from './launch'

const HASH = '08ada5a7a6183aae1e09d831df6748d566095a10'
const magnet = `magnet:?xt=urn:btih:${HASH}&dn=A%20B&tr=http://t/a`

afterEach(() => {
  cleanup()
  delete (window as { launchQueue?: unknown }).launchQueue
  window.history.replaceState(null, '', '/')
})

test.each([
  ['/', ''],
  [`/?torrent=${encodeURIComponent(magnet)}`, magnet],
  ['/?torrent=web%2Btorrs%3A%2F%2Fabc', 'torrs://abc'],
  [
    `/?share_title=Film&share_text=${encodeURIComponent(`look: magnet:?xt=urn:btih:${HASH} !`)}`,
    `magnet:?xt=urn:btih:${HASH}`,
  ],
  ['/?share_title=Film&share_url=https%3A%2F%2Fsite%2Fa.torrent', 'https://site/a.torrent'],
  [`/?share_text=${HASH}`, HASH],
  ['/?share_text=nothing', ''],
])('the link in %s', (address, link) => {
  expect(linkInAddress(address)).toBe(link)
})

test('a link in the address is added once', () => {
  window.history.replaceState(null, '', '/?torrent=torrs%3A%2F%2Fabc&lang=ru#/search')
  const { result } = renderHook(useLaunch)
  expect(result.current[0]).toEqual({ source: 'torrs://abc' })
  expect(window.location.search + window.location.hash).toBe('?lang=ru#/search')
  act(() => result.current[1]())
  expect(result.current[0]).toBeNull()
})

test('the system hands over files and links while the page is open', async () => {
  let consumer: (params: unknown) => Promise<void> = async () => {}
  Object.assign(window, { launchQueue: { setConsumer: (given: typeof consumer) => (consumer = given) } })
  const { result } = renderHook(useLaunch)
  expect(result.current[0]).toBeNull()
  const file = new File(['d'], 'film.torrent')
  await act(() => consumer({ files: [{ getFile: () => Promise.resolve(file) }], targetURL: 'http://localhost/' }))
  expect(result.current[0]).toEqual({ files: [file] })
  await act(() => consumer({ files: [], targetURL: 'http://localhost/?torrent=torrs%3A%2F%2Fdef' }))
  expect(result.current[0]).toEqual({ source: 'torrs://def' })
})

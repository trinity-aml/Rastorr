import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act } from 'react-dom/test-utils'

import useLaunch, { linkInAddress } from './useLaunch'

const HASH = '08ada5a7a6183aae1e09d831df6748d566095a10'
let container
let launch
const Page = () => {
  ;[launch] = useLaunch()
  return null
}
const open = () =>
  act(async () => {
    mountComponent(<Page />, container)
  })

beforeEach(() => {
  container = document.createElement('div')
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  delete window.launchQueue
  window.history.replaceState(null, '', '/')
})

test.each([
  ['/', ''],
  [
    `/?torrent=${encodeURIComponent(`magnet:?xt=urn:btih:${HASH}&dn=A%20B&tr=http://t/a`)}`,
    `magnet:?xt=urn:btih:${HASH}&dn=A%20B&tr=http://t/a`,
  ],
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

test('a link in the address is added once', async () => {
  window.history.replaceState(null, '', '/?torrent=torrs%3A%2F%2Fabc&lang=ru')
  await open()
  expect(launch).toEqual({ source: 'torrs://abc' })
  expect(window.location.search).toBe('?lang=ru')
})

test('the system hands over files and links while the page is open', async () => {
  let consumer
  window.launchQueue = {
    setConsumer: given => {
      consumer = given
    },
  }
  await open()
  expect(launch).toBeNull()
  const file = new File(['d'], 'film.torrent')
  await act(() => consumer({ files: [{ getFile: () => Promise.resolve(file) }], targetURL: 'http://localhost/' }))
  expect(launch).toEqual({ files: [file] })
  await act(() => consumer({ files: [], targetURL: 'http://localhost/?torrent=torrs%3A%2F%2Fdef' }))
  expect(launch).toEqual({ source: 'torrs://def' })
})

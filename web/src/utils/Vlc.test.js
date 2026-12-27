import { vlcLink } from './Vlc'

const LINUX = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36'
const link = 'http://192.168.1.5:8090/stream/Show%20S01E02.mkv?link=abc&index=2&play'
const mockUserAgent = value => jest.spyOn(window.navigator, 'userAgent', 'get').mockReturnValue(value)

afterEach(() => jest.restoreAllMocks())

test.each([
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36',
  'Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Mobile Safari/537.36',
  'Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
])('other systems have vlc://: %s', userAgent => {
  mockUserAgent(userAgent)
  expect(vlcLink(link)).toBe(`vlc://${link}`)
})

test('on Linux VLC gets a playlist over the scheme that it registers', () => {
  mockUserAgent(LINUX)
  const playlist = '192.168.1.5:8090/stream/Show%20S01E02.mkv.m3u?link=abc&index=2&m3u'
  expect(vlcLink(link)).toBe(`icyx://${playlist}`)
  // a browser must not change the link
  expect(new URL(vlcLink(link)).href).toBe(`icyx://${playlist}`)
  expect(vlcLink(link.replace('http:', 'https:'))).toBe(`https://${playlist}`)
  expect(vlcLink(link.replace('http:', 'https:'), 'http://192.168.1.5:8091')).toBe(
    `icyx://${playlist.replace(':8090', ':8091')}`,
  )
})

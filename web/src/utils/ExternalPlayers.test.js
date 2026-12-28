import { externalPlayers, playlistPlayers } from './ExternalPlayers'

const IPHONE =
  'Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 Version/19.0 Mobile Safari/604.1'
const ANDROID =
  'Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Mobile Safari/537.36'
const LINUX = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36'
const mockUserAgent = value => jest.spyOn(window.navigator, 'userAgent', 'get').mockReturnValue(value)
const base = 'http://192.168.1.5:8090'
const names = players => players.map(({ name }) => name)

beforeEach(() => {
  ;['isInfuseUsed', 'isVidHubUsed', 'isVlcUsed', 'isIinaUsed'].forEach(key => localStorage.setItem(key, 'true'))
  localStorage.setItem('isMoventoUsed', 'false')
})
afterEach(() => {
  localStorage.clear()
  jest.restoreAllMocks()
})

test('only players of this system are offered, and only if they are switched on', () => {
  mockUserAgent(IPHONE)
  expect(names(externalPlayers())).toEqual(['Infuse', 'VidHub', 'VLC'])
  mockUserAgent(ANDROID)
  expect(names(externalPlayers())).toEqual(['VidHub', 'VLC'])
  localStorage.clear()
  expect(externalPlayers()).toEqual([])
})

test('a file is opened in VidHub', () => {
  mockUserAgent(ANDROID)
  const [vidhub] = externalPlayers()
  expect(vidhub.file("/stream/It's.mkv?link=ab&index=2&play", base)).toBe(
    "open-vidhub://x-callback-url/play?url=http%3A%2F%2F192.168.1.5%3A8090%2Fstream%2FIt's.mkv%3Flink%3Dab%26index%3D2%26play",
  )
})

test('several files are played from the chosen one', () => {
  const files = [
    { id: 5, path: 'Show/Show S01E05.mkv' },
    { id: 6, path: 'Show/Show S01E06.mkv' },
  ]
  const open = () => playlistPlayers({ hash: 'ab', name: 'Show 1', files, base })
  mockUserAgent(LINUX)
  expect(open()).toEqual([{ name: 'VLC', href: 'icyx://192.168.1.5:8090/stream/Show%201.m3u?link=ab&index=5&m3u' }])
  mockUserAgent(IPHONE)
  const [infuse, vlc] = open()
  expect(vlc.href).toBe('vlc://http://192.168.1.5:8090/stream/Show%201.m3u?link=ab&index=5&m3u')
  const query = new URL(infuse.href).searchParams
  expect(query.getAll('url')).toEqual([
    `${base}/stream/Show%20S01E05.mkv?link=ab&index=5&play`,
    `${base}/stream/Show%20S01E06.mkv?link=ab&index=6&play`,
  ])
  expect(query.getAll('filename')).toEqual(['Show S01E05.mkv', 'Show S01E06.mkv'])
})

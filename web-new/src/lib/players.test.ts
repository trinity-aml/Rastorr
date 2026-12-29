import { chosenPlayers, filesPlayers, vlcLink } from './players'
import { pretendToBe } from '~/test/tools'

const base = 'http://192.168.1.5:8090'
const names = () => chosenPlayers().map(({ name }) => name)
const switchOn = () => {
  ;['isInfuseUsed', 'isVidHubUsed', 'isVlcUsed', 'isIinaUsed'].forEach(key => localStorage.setItem(key, 'true'))
  localStorage.setItem('isMoventoUsed', 'false')
}

test('only players of this system are offered, and only if they are switched on', () => {
  switchOn()
  pretendToBe('iPhone')
  expect(names()).toEqual(['Infuse', 'VidHub', 'VLC'])
  pretendToBe('android')
  expect(names()).toEqual(['VidHub', 'VLC'])
  localStorage.clear()
  expect(names()).toEqual([])
})

test('a file is opened in VidHub', () => {
  switchOn()
  pretendToBe('android')
  expect(chosenPlayers()[0].file("/stream/It's.mkv?link=ab&index=2&play", base)).toBe(
    "open-vidhub://x-callback-url/play?url=http%3A%2F%2F192.168.1.5%3A8090%2Fstream%2FIt's.mkv%3Flink%3Dab%26index%3D2%26play",
  )
})

test('several files are played from the chosen one', () => {
  switchOn()
  const files = [
    { id: 5, path: 'Show/Show S01E05.mkv' },
    { id: 6, path: 'Show/Show S01E06.mkv' },
  ]
  const open = () => filesPlayers('ab', 'Show 1', files, base)
  pretendToBe('linux')
  expect(open()).toEqual([{ name: 'VLC', href: 'icyx://192.168.1.5:8090/stream/Show%201.m3u?link=ab&index=5&m3u' }])
  pretendToBe('iPhone')
  const [infuse, vlc] = open()
  expect(vlc.href).toBe('vlc://http://192.168.1.5:8090/stream/Show%201.m3u?link=ab&index=5&m3u')
  const query = new URL(infuse.href).searchParams
  expect(query.getAll('url')).toEqual([
    `${base}/stream/Show%20S01E05.mkv?link=ab&index=5&play`,
    `${base}/stream/Show%20S01E06.mkv?link=ab&index=6&play`,
  ])
  expect(query.getAll('filename')).toEqual(['Show S01E05.mkv', 'Show S01E06.mkv'])
})

describe('VLC', () => {
  const link = 'http://192.168.1.5:8090/stream/Show%20S01E02.mkv?link=abc&index=2&play'

  test.each(['windows', 'android', 'tv'] as const)('has vlc:// on %s', system => {
    pretendToBe(system)
    expect(vlcLink(link, null)).toBe(`vlc://${link}`)
  })

  test('gets a playlist over the scheme that it registers on Linux', () => {
    pretendToBe('linux')
    const playlist = '192.168.1.5:8090/stream/Show%20S01E02.mkv.m3u?link=abc&index=2&m3u'
    expect(vlcLink(link, null)).toBe(`icyx://${playlist}`)
    // a browser must not change the link
    expect(new URL(vlcLink(link, null)).href).toBe(`icyx://${playlist}`)
    expect(vlcLink(link.replace('http:', 'https:'), null)).toBe(`https://${playlist}`)
    expect(vlcLink(link.replace('http:', 'https:'), 'http://192.168.1.5:8091')).toBe(
      `icyx://${playlist.replace(':8090', ':8091')}`,
    )
  })
})

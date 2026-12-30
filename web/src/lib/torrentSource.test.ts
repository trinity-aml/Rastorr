import { createHash } from 'node:crypto'

import { libraryAsJson, libraryAsMagnets, libraryAsTorrs, parseLibrary } from './library'
import { findPosters, shortTitle } from './posters'
import { forgetTmdb } from './tmdb'
import { describeTitle, episodeLabel, tidyTitle } from './titles'
import { hashOfSource, isTorrentSource, nameOfSource, readTorrent, sha1, titleOf } from './torrentSource'
import { mockServer } from '~/test/tools'

const HASH = '08ada5a7a6183aae1e09d831df6748d566095a10'
const bytes = (text: string) => new TextEncoder().encode(text)

test('what can be added', () => {
  const magnets = [`magnet:?xt=urn:btih:${HASH}`, `magnet:?dn=x&xt=urn:btmh:1220ab&xt=urn%3Abtih%3A${HASH}#y`]
  const good = [HASH, HASH.toUpperCase(), 'BCW2LJ5GDA5K4HQJ3AY56Z2I2VTASWQQ', ...magnets, 'http://x/y', 'torrs://abc']
  expect([...good, 'x.torrent'].every(isTorrentSource)).toBe(true)
  const bad = ['', 'film', 'magnet:', 'ftp://x/y', 'g'.repeat(40), '1'.repeat(32), 'magnet:?xt=urn:btmh:1220ab']
  expect(bad.some(isTorrentSource)).toBe(false)
})

test('the hash of a source', () => {
  expect(hashOfSource(`magnet:?dn=x&xt=urn:btih:${HASH.toUpperCase()}&tr=y`)).toBe(HASH)
  expect(hashOfSource(HASH)).toBe(HASH)
  // the same in the short spelling
  expect(hashOfSource('magnet:?xt=urn:btih:BCW2LJ5GDA5K4HQJ3AY56Z2I2VTASWQQ')).toBe(HASH)
  expect(hashOfSource('http://x/y')).toBe('')
})

test.each([0, 3, 55, 56, 63, 64, 1000])('sha1 of %i bytes', length => {
  const data = Uint8Array.from({ length }, (_, index) => (index * 37) % 256)
  expect(sha1(data)).toBe(createHash('sha1').update(data).digest('hex'))
})

describe('a .torrent file', () => {
  const info = 'd5:filesld6:lengthi5e4:pathl3:sub9:Файлeed6:lengthi6e4:pathl5:b.mkveee4:name4:Show6:pieces2:ab12e'
  test('says its name, hash and files', () => {
    const files = 'd5:filesld6:lengthi5e4:pathl3:sub8:Файлeed6:lengthi6e4:pathl5:b.mkveee4:name4:Show6:pieces2:abe'
    const torrent = readTorrent(bytes(`d8:announce3:url4:info${files}e`))
    expect(torrent).toEqual({
      name: 'Show',
      files: ['sub/Файл', 'b.mkv'],
      hash: createHash('sha1').update(files).digest('hex'),
    })
  })
  test('with one file is called like that', () => {
    expect(readTorrent(bytes('d4:infod6:lengthi5e4:name5:a.mkv6:pieces0:ee'))).toMatchObject({ files: ['a.mkv'] })
  })
  test.each(['', 'hello', 'd4:info', 'd4:infoi5ee', 'i5e', `d4:info${info}`, 'l'.repeat(5000), '9999999999:a'])(
    'is not: %s',
    text => {
      expect(() => readTorrent(bytes(text))).toThrow()
    },
  )
})

test('the name of a source', async () => {
  mockServer({ '/a.torrent': 'd4:infod6:lengthi5e4:name22:Film.2020.1080p.WEB.mkv6:pieces0:ee' })
  expect(await nameOfSource(`magnet:?xt=urn:btih:${HASH}&dn=A+%D0%AF`)).toEqual({ name: 'A Я', files: [] })
  expect(await nameOfSource(HASH)).toEqual({ name: '', files: [] })
  expect(await nameOfSource('http://localhost:3000/none.torrent')).toEqual({ name: '', files: [] })
})

test('titles', () => {
  expect(titleOf({ name: 'Some.Long.Show.Name.S01.1080p', files: ['x/Show.S01E01.mkv'] })).toBe('Show')
  expect(titleOf({ name: 'Film 2020 1080p', files: [] })).toBe('Film')
  expect(describeTitle({ title: '', name: 'Film.2020.1080p.WEB-DL' })).toEqual({
    text: 'Film',
    year: 2020,
    resolution: '1080p',
  })
  expect(describeTitle({ title: 'My film', name: 'Film.2020.1080p' })).toMatchObject({ text: 'My film', year: 2020 })
  expect([tidyTitle('Film (2020'), tidyTitle('Film [a] | '), tidyTitle('Long...'), tidyTitle('(')]).toEqual([
    'Film',
    'Film [a]',
    'Long…',
    '(',
  ])
  expect(episodeLabel('Show/Show.S01E02.1080p.mkv', 1)).toBe('S01E02 · Show')
  expect(episodeLabel('Show/Шоу 3 сезон 5 серия.mkv', 1)).toMatch(/^S03E05/)
  expect(episodeLabel('Song.mp3', 1)).toBe('2. Song')
})

test('the library is exported in three formats, and all can be read again', () => {
  const torrents = [
    { hash: HASH, title: 'Фильм', stat: 5, category: 'movie', poster: 'p', torrs_hash: 'token' },
    { hash: 'b'.repeat(40), title: '', name: 'b', stat: 5 },
  ]
  const magnets = [
    `magnet:?xt=urn:btih:${HASH}&dn=${encodeURIComponent('Фильм')}`,
    `magnet:?xt=urn:btih:${'b'.repeat(40)}&dn=b`,
  ]
  expect(parseLibrary(libraryAsMagnets(torrents)).map(({ link }) => link)).toEqual(magnets)
  expect(parseLibrary(libraryAsTorrs(torrents)).map(({ link }) => link)).toEqual([
    'torrs://token',
    // it does not run, and the server gives no token for it
    magnets[1],
  ])
  expect(parseLibrary(libraryAsJson(torrents))).toEqual([
    { link: 'torrs://token', title: 'Фильм', category: 'movie', poster: 'p' },
    { link: magnets[1], title: 'b', category: '', poster: '' },
  ])
  expect(parseLibrary(`\n${HASH}\r\nrubbish\n`).map(({ link }) => link)).toEqual([HASH])
  expect(parseLibrary('[broken')).toEqual([])
})

describe('posters', () => {
  beforeEach(forgetTmdb)

  test('come from TMDB if there is a key', async () => {
    const requests = mockServer({
      '/tmdb/settings': { APIKey: 'k', APIURL: 'http://localhost/api/3', ImageURL: 'image.host/' },
      '/api/3/search/multi': { results: [{ poster_path: '/a.jpg' }, {}] },
    })
    expect(await findPosters('Film', 'en')).toEqual(['https://image.host/t/p/w300/a.jpg'])
    expect(await findPosters('Film', 'ru')).toEqual(['https://imagetmdb.com/t/p/w300/a.jpg'])
    expect(requests[1].query).toEqual({
      api_key: 'k',
      language: 'en',
      include_image_language: 'en,null,en',
      query: 'Film',
    })
  })

  test('are not asked for without a key', async () => {
    const requests = mockServer({ '/tmdb/settings': { APIKey: '' } })
    expect(await findPosters('Film')).toEqual([])
    expect(requests).toHaveLength(1)
  })

  test('are looked for with a short title', () => {
    expect(shortTitle('Фильм / The Film (2020) BDRip')).toBe('Фильм')
    expect(shortTitle('One two three four five six')).toBe('One two three four')
  })
})

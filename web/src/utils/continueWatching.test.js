import { unfinishedFiles } from './continueWatching'

jest.mock('i18n', () => ({ t: key => key }))
jest.mock('./GoogleCast', () => ({ canBrowserPlay: link => !link.includes('.avi') }))

const torrent = (hash, timestamp, names) => ({
  hash,
  timestamp,
  file_stats: names.map((path, index) => ({ id: index + 1, path })),
})
const show = torrent('show', 1, ['S01E01.mp4', 'S01E02.mp4', 'S01E03.mp4'])
const find = (viewed, { history = {}, torrents = [show] } = {}) =>
  unfinishedFiles({
    torrents,
    viewed: viewed.map(([hash, file, timecode]) => ({ hash, file_index: file, timecode })),
    history,
    gstRuntime: { built_in: false },
  }).map(({ torrent: { hash }, file, position }) => [hash, file.id, position])

test('an episode that was left goes on, but not if a later one was watched since', () => {
  expect(
    find([
      ['show', 1, 0],
      ['show', 2, 700],
    ]),
  ).toEqual([['show', 2, 700]])
  expect(
    find([
      ['show', 1, 700],
      ['show', 2, 0],
    ]),
  ).toEqual([])
  // this browser knows better which was the last
  expect(
    find(
      [
        ['show', 1, 700],
        ['show', 2, 900],
      ],
      { history: { show: { file: 1 } } },
    ),
  ).toEqual([['show', 1, 700]])
  // another device has played a later one
  expect(
    find(
      [
        ['show', 1, 0],
        ['show', 3, 900],
      ],
      { history: { show: { file: 1 } } },
    ),
  ).toEqual([['show', 3, 900]])
})

test('a film that has just begun, is over, is gone or cannot be played is not in the list', () => {
  const film = torrent('film', 2, ['Film.avi'])
  const viewed = [
    ['show', 1, 9],
    ['film', 1, 500],
    ['gone', 1, 500],
    ['show', 9, 0],
  ]
  expect(find(viewed, { torrents: [show, film] })).toEqual([])
  expect(find([['show', 9, 500]])).toEqual([])
  expect(find([['show', 1, 500]], { torrents: null })).toEqual([])
})

test('what was played last is the first, and then what was added last', () => {
  const torrents = ['a', 'b', 'c', 'd'].map((hash, index) => torrent(hash, index, ['Film.mp4']))
  const viewed = ['a', 'b', 'c', 'd'].map(hash => [hash, 1, 60])
  const history = { a: { file: 1, time: 5 }, b: { file: 1, time: 7 } }
  expect(find(viewed, { torrents, history }).map(([hash]) => hash)).toEqual(['b', 'a', 'd', 'c'])
})

test('files of a torrent that is not running are known from what is saved', () => {
  const saved = { hash: 'saved', data: JSON.stringify({ TorrServer: { Files: [{ id: 1, path: 'Film.mp4' }] } }) }
  expect(find([['saved', 1, 60]], { torrents: [saved, { hash: 'show', data: '{' }] })).toEqual([['saved', 1, 60]])
})

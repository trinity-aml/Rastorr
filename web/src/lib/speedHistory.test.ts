import { bufferAhead } from './bufferAhead'
import { cacheCells, joinCells } from './cacheMap'
import { axisEnd, rememberSpeeds, SPAN, speedHistory, withoutGaps } from './speedHistory'
import type { CachePiece } from './types'

const torrent = (hash: string, down?: number, up?: number) => ({
  hash,
  title: '',
  stat: 3,
  download_speed: down,
  upload_speed: up,
})

test('speeds are remembered for three minutes, from the first byte on', () => {
  // a torrent out of the database has no speeds
  rememberSpeeds([torrent('a', 0, 0), torrent('b')], 1000)
  expect(speedHistory('a')).toEqual([])
  rememberSpeeds([torrent('a', 5, 0), torrent('b')], 2000)
  rememberSpeeds([torrent('a', 0, 0)], 3000)
  expect(speedHistory('a')).toEqual([
    { time: 2000, down: 5, up: 0 },
    { time: 3000, down: 0, up: 0 },
  ])
  expect(speedHistory('b')).toBe(speedHistory('c'))
  rememberSpeeds([torrent('a', 0, 0)], 2000 + SPAN)
  expect(speedHistory('a')).toEqual([])

  rememberSpeeds([torrent('a', 5, 0)], 4000 + SPAN)
  // deleted
  rememberSpeeds([], 5000 + SPAN)
  expect(speedHistory('a')).toEqual([])
})

test('the axis ends at an even speed', () => {
  expect([0, 1500, 3.1e6, 41e6, 1e8, 9.1e8, 1.1e9].map(axisEnd)).toEqual([2000, 2000, 4e6, 1e8, 1e8, 1e9, 2e9])
})

test('nothing is drawn where nothing is known', () => {
  const samples = [1000, 2000, 9000, 10000].map(time => ({ time, down: 0, up: 0 }))
  expect(withoutGaps(samples)).toEqual([samples.slice(0, 2), samples.slice(2)])
})

const piece = (Id: number, Size: number): [number, CachePiece] => [
  Id,
  { Id, Size, Length: 1000, Completed: Size === 1000, Priority: Id === 14 ? 3 : 0 },
]

describe('what is loaded ahead', () => {
  const Pieces = Object.fromEntries([10, 11, 12, 13, 15].map(id => piece(id, 1000)).concat([piece(14, 500)]))
  const cache = { PiecesLength: 1000, Pieces }

  test('ends at the first hole', () => {
    const ahead = bufferAhead({ ...cache, Readers: [{ Start: 9, Reader: 10, End: 21 }] }, 12000)
    expect(ahead).toEqual({ loaded: 3000, wanted: 10000, seconds: 2 })
  })

  test('is that of the film, not of a program that looks something up', () => {
    const readers = [
      { Start: 0, Reader: 0, End: 9 },
      { Start: 9, Reader: 11, End: 21 },
      { Start: 90, Reader: 99, End: 100 },
    ]
    expect(bufferAhead({ ...cache, Readers: readers }, 0)).toEqual({ loaded: 2000, wanted: 9000, seconds: null })
  })

  test('is not known if nobody reads or the end is near', () => {
    expect(bufferAhead({ ...cache, Readers: [] }, 0)).toBeNull()
    expect(bufferAhead({ ...cache, Readers: [{ Start: 9, Reader: 20, End: 21 }] }, 0)).toBeNull()
    expect(bufferAhead({}, 0)).toBeNull()
  })
})

describe('the map of the cache', () => {
  const cache = {
    Capacity: 3000,
    PiecesLength: 1000,
    PiecesCount: 100,
    Pieces: Object.fromEntries([piece(2, 1000), piece(14, 500)]),
    Readers: [{ Start: 12, Reader: 13, End: 16 }],
  }

  test('has all pieces, or only those that matter', () => {
    expect(cacheCells(cache, true)).toHaveLength(100)
    const cells = cacheCells(cache, false)
    expect(cells.map(({ filled }) => filled)).toEqual([1, 0, 0, 0.5, 0])
    expect(cells.map(({ isReader }) => isReader)).toEqual([false, false, true, false, false])
    expect(cells.map(({ isWanted }) => isWanted)).toEqual([false, true, true, true, true])
    expect(cacheCells({}, true)).toEqual([])
  })

  test('joins pieces when there are too many', () => {
    const joined = joinCells(cacheCells(cache, true), 30)
    expect(joined).toHaveLength(25)
    expect(joined[0]).toMatchObject({ filled: 0.25, isWanted: false })
    expect(joined[3]).toMatchObject({ filled: 0.125, priority: 3, isReader: true, isWanted: true })
    const few = cacheCells(cache, false)
    expect(joinCells(few, 30)).toBe(few)
  })
})

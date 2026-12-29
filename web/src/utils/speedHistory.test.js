import bufferAhead from './bufferAhead'
import { axisEnd, rememberSpeeds, SPAN, speedHistory, withoutGaps } from './speedHistory'

const torrent = (hash, down, up) => ({ hash, download_speed: down, upload_speed: up })

test('speeds are remembered for three minutes, from the first byte on', () => {
  // a torrent out of the database has no speeds
  rememberSpeeds([torrent('a', 0, 0), { hash: 'b' }], 1000)
  expect(speedHistory('a')).toEqual([])
  rememberSpeeds([torrent('a', 5, 0), { hash: 'b' }], 2000)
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
  const samples = [1000, 2000, 9000, 10000].map(time => ({ time }))
  expect(withoutGaps(samples)).toEqual([samples.slice(0, 2), samples.slice(2)])
})

describe('what is loaded ahead', () => {
  const pieces = (...complete) => Object.fromEntries(complete.map(id => [id, { Completed: true }]))
  const cache = { PiecesLength: 1000, Pieces: { ...pieces(10, 11, 12, 13, 15), 14: { Completed: false } } }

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
    expect(bufferAhead({ ...cache, Readers: [] })).toBeNull()
    expect(bufferAhead({ ...cache, Readers: [{ Start: 9, Reader: 20, End: 21 }] })).toBeNull()
    expect(bufferAhead({})).toBeNull()
  })
})

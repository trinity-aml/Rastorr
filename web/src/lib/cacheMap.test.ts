import { isWaiting } from './bufferAhead'
import { cacheCells, fitCells, GAP, roomFor } from './cacheMap'

const heightOf = (count: number, { columns, size }: { columns: number; size: number }) =>
  Math.ceil(count / columns) * (size + GAP) - GAP

test('the cells take two lines or more and stay inside', () => {
  for (const width of [314, 529, 806]) {
    for (const height of [160, 225]) {
      for (const count of [2, 5, 10, 18, 34, 66]) {
        const cells = fitCells(count, width, height)
        expect(Math.ceil(count / cells.columns)).toBeGreaterThanOrEqual(2)
        expect(cells.columns * (cells.size + GAP) - GAP).toBeLessThanOrEqual(width)
        // 66 pieces on a phone are the only ones to scroll for
        if (width > 314 || count < 66) expect(heightOf(count, cells)).toBeLessThanOrEqual(height)
      }
    }
  }
})

test('fewer pieces are larger ones', () => {
  const [few, usual, many] = [10, 66, 514].map(count => fitCells(count, 529, 225).size)
  expect(few).toBeGreaterThan(usual)
  expect(usual).toBeGreaterThan(many)
})

test('one piece, none, or no width yet is no trouble', () => {
  expect(fitCells(1, 529, 225).columns).toBe(1)
  expect(fitCells(0, 529, 225).columns).toBeGreaterThanOrEqual(1)
  expect(fitCells(66, 0, 0).columns).toBeGreaterThanOrEqual(1)
})

test('there is room for as many pieces as the cache holds, but not for more than there are', () => {
  expect(roomFor({ Capacity: 640, PiecesLength: 10, PiecesCount: 1000 })).toBe(66)
  expect(roomFor({ Capacity: 640, PiecesLength: 10, PiecesCount: 7 })).toBe(7)
  expect(roomFor({})).toBe(0)
})

test('a film waits if nobody who reads has the piece they have come to', () => {
  const Pieces = { 5: { Id: 5, Length: 10, Size: 10, Completed: true, Priority: 0 } }
  const at = (...places: number[]) => ({ Pieces, Readers: places.map(Reader => ({ Start: 0, End: 9, Reader })) })
  expect(isWaiting(at(6))).toBe(true)
  expect(isWaiting(at(5))).toBe(false)
  // the end of the file is looked up while the film goes on
  expect(isWaiting(at(5, 8))).toBe(false)
  expect(isWaiting({ Pieces, Readers: [] })).toBe(false)
})

test('after a jump there are not more cells than the cache has room for, and the place that is read is one of them', () => {
  const full = (from: number, to: number) =>
    Object.fromEntries(
      Array.from({ length: to - from }, (_, index) => [
        from + index,
        { Id: from + index, Length: 10, Size: 10, Completed: true, Priority: 0 },
      ]),
    )
  const cache = { Capacity: 640, PiecesLength: 10, PiecesCount: 1000, Readers: [{ Start: 500, End: 564, Reader: 503 }] }
  const lengths = [
    { ...cache, Pieces: {} },
    { ...cache, Pieces: full(0, 64) },
    { ...cache, Pieces: { ...full(30, 64), ...full(500, 530) } },
    { ...cache, Pieces: full(500, 564) },
  ].map(state => {
    const cells = cacheCells(state, false)
    expect(cells.filter(({ isReader }) => isReader)).toHaveLength(1)
    return cells.length
  })
  expect(lengths).toEqual([64, 66, 66, 64])
  expect(cacheCells(cache, true)).toHaveLength(1000)
})

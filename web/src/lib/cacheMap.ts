import type { CacheState } from './types'

export interface Cell {
  // how full it is, from 0 to 1
  filled: number
  priority: number
  isReader?: boolean
  isWanted?: boolean
}

// How many cells the pieces around the film take that the cache has room for. A piece at each end is there in part.
export const roomFor = ({ Capacity: capacity = 0, PiecesLength: length = 0, PiecesCount: count = 0 }: CacheState) =>
  length ? Math.min(Math.round(capacity / length) + 2, count) : 0

// The pieces of a torrent as cells. Without `isWhole` only what is in the cache, and as many of the pieces to come as
// there is room for: a film has thousands.
export const cacheCells = (cache: CacheState, isWhole: boolean) => {
  const { PiecesCount: count = 0, Pieces: pieces = {}, Readers: readers } = cache
  const isReader = (index: number) => !!readers?.some(({ Reader }) => Reader === index)
  const isWanted = (index: number) => !!readers?.some(({ Start, End }) => index >= Start && index < End)
  const isThere = (index: number) => (pieces[index]?.Size || 0) > 0
  const cell = (index: number): Cell => {
    const { Size: size = 0, Length: length = 0, Priority: priority = 0 } = pieces[index] || {}
    return {
      filled: length ? Math.min(size / length, 1) : 0,
      priority,
      isReader: isReader(index),
      isWanted: isWanted(index),
    }
  }
  const all = Array.from({ length: count }, (_, index) => index)
  if (isWhole) return all.map(cell)

  // after a jump the old pieces are still there while the new ones are waited for
  let free = roomFor(cache) - all.filter(index => isThere(index) || isReader(index)).length
  return all
    .filter(index => {
      if (isThere(index) || isReader(index)) return true
      if (!isWanted(index) || free <= 0) return false
      free -= 1
      return true
    })
    .map(cell)
}

// Joins neighbours until there are not more than `most`. A joined cell shows the average, the marks and the highest
// priority of its pieces.
export const joinCells = (cells: Cell[], most: number): Cell[] => {
  if (cells.length <= most || most < 1) return cells
  const size = Math.ceil(cells.length / most)
  return Array.from({ length: Math.ceil(cells.length / size) }, (_, index) => {
    const part = cells.slice(index * size, (index + 1) * size)
    return {
      filled: part.reduce((sum, { filled }) => sum + filled, 0) / part.length,
      priority: Math.max(...part.map(({ priority }) => priority)),
      isReader: part.some(({ isReader }) => isReader),
      isWanted: part.some(({ isWanted }) => isWanted),
    }
  })
}

export const GAP = 5
const LEAST = 24
const MOST = 60

// The largest cells of which so many fit, in two lines or more. If even the smallest do not fit, the rest is
// reached by scrolling.
export const fitCells = (count: number, width: number, height: number) => {
  const columnsOf = (size: number) => Math.max(Math.floor((width + GAP) / (size + GAP)), 1)
  let best = { columns: columnsOf(LEAST), size: LEAST }
  let isFound = false
  for (let columns = 1; columns <= Math.min(columnsOf(LEAST), Math.ceil(count / 2)); columns += 1) {
    const size = Math.min(Math.floor((width + GAP) / columns) - GAP, MOST)
    const isInside = Math.ceil(count / columns) * (size + GAP) - GAP <= height
    // of cells of the same size the wider picture is the better one
    if (isInside && (!isFound || size >= best.size)) {
      best = { columns, size }
      isFound = true
    }
  }
  return best
}

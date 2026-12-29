import type { CacheState } from './types'

export interface Cell {
  // how full it is, from 0 to 1
  filled: number
  priority: number
  isReader?: boolean
  isWanted?: boolean
}

// The pieces of a torrent as cells. Without `isWhole` only those around the places where it is read and those that
// are in the cache: a film has thousands.
export const cacheCells = (
  { PiecesCount: count = 0, Pieces: pieces = {}, Readers: readers }: CacheState,
  isWhole: boolean,
) => {
  const cell = (index: number): Cell => {
    const { Size: size = 0, Length: length = 0, Priority: priority = 0 } = pieces[index] || {}
    return {
      filled: length ? Math.min(size / length, 1) : 0,
      priority,
      isReader: readers?.some(({ Reader }) => Reader === index),
      isWanted: readers?.some(({ Start, End }) => index >= Start && index < End),
    }
  }
  const cells = Array.from({ length: count }, (_, index) => index)
  return (
    isWhole
      ? cells
      : cells.filter(
          index => (pieces[index]?.Size || 0) > 0 || readers?.some(({ Start, End }) => index >= Start && index < End),
        )
  ).map(cell)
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

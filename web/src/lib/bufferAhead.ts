import type { CacheState } from './types'

// How much is loaded without a hole after the place where a film is read, and how much there is room for, or null
// if nobody reads or everything up to the end is there. `seconds` is null without a bit rate.
export const bufferAhead = (
  { Readers: readers, Pieces: pieces, PiecesLength: pieceLength = 0 }: CacheState,
  bitRate: number,
) => {
  // Programs open several connections to look something up. The film is the one with the most ahead.
  const ahead = (readers || [])
    // the piece that is read now does not count, it may be nearly over
    .map(({ Reader: place, End: end }) => {
      let count = 0
      while (place + 1 + count < end && pieces?.[place + 1 + count]?.Completed) count += 1
      return { count, room: end - place - 1 }
    })
    .filter(({ room }) => room > 0)
    .sort((a, b) => b.count - a.count)[0]
  if (!ahead) return null

  const loaded = ahead.count * pieceLength
  return { loaded, wanted: ahead.room * pieceLength, seconds: bitRate ? (loaded * 8) / bitRate : null }
}

// Whether the piece somebody has come to is not there yet, for everybody who reads
export const isWaiting = ({ Readers: readers, Pieces: pieces }: CacheState) =>
  !!readers?.length && readers.every(({ Reader: place }) => !pieces?.[place]?.Completed)

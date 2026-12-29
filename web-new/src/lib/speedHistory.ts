import type { Torrent } from './types'

export interface Sample {
  time: number
  down: number
  up: number
}

// How far back the speeds are remembered
export const SPAN = 3 * 60 * 1000
// Without an answer for so long nothing is known about the time between
const GAP = 5000
// Even steps, half of which is even too
const STEPS = [2, 4, 10, 20, 40, 100, 200, 400, 1000]

const NOTHING: Sample[] = []
const histories = new Map<string, Sample[]>()

export const speedHistory = (hash: string) => histories.get(hash) || NOTHING

// To be called with every list of the torrents. They are remembered from the moment the page is open, so that there
// is something to see when the details of a torrent are opened.
export const rememberSpeeds = (torrents?: Torrent[], now = Date.now()) => {
  const known = new Set<string>()
  torrents?.forEach(({ hash, download_speed: down = 0, upload_speed: up = 0 }) => {
    const history = speedHistory(hash).filter(({ time }) => time > now - SPAN)
    // nothing is kept about torrents nobody downloads
    if (!down && !up && !history.some(sample => sample.down || sample.up)) return
    known.add(hash)
    histories.set(hash, [...history, { time: now, down, up }])
  })
  histories.forEach((_, hash) => !known.has(hash) && histories.delete(hash))
}

// The end of the axis for the highest speed, both in bits per second
export const axisEnd = (highest: number) => {
  let unit = 1000
  while (highest > 1000 * unit) unit *= 1000
  return unit * STEPS.find(step => step * unit >= highest)!
}

// The lines of a chart between which nothing is known
export const withoutGaps = (history: Sample[]) =>
  history.reduce<Sample[][]>((parts, sample) => {
    const last = parts[parts.length - 1]
    if (last && sample.time - last[last.length - 1].time <= GAP) last.push(sample)
    else parts.push([sample])
    return parts
  }, [])

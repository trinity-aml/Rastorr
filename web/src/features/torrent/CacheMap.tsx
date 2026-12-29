import { memo, useEffect, useMemo, useRef } from 'react'
import { useTranslation } from 'react-i18next'

import { cacheCells, fitCells, GAP, joinCells, roomFor, type Cell } from '~/lib/cacheMap'
import type { CacheState } from '~/lib/types'
import { useTheme } from '~/ui/theme'
import { useWidth } from '~/ui/useWidth'

// Of the whole torrent
const SMALL = { size: 14, gap: 3 }
// Browsers refuse a canvas that is too big, and the limit differs: Safari has 16 million dots for all
const MOST_DOTS = 8 * 1024 * 1024
const MOST_HEIGHT = 16000
// What the priorities of the server are called
const LETTERS = ['', '', 'H', 'R', 'N', 'A']
const EMPTY: Cell = { filled: 0, priority: 0 }

// What the letters mean, the most urgent first
export const Letters = () => {
  const { t } = useTranslation()
  return (
    <ul className='letters soft'>
      {(['A', 'N', 'R', 'H'] as const).map(letter => (
        <li key={letter}>
          <b>{letter}</b>
          {t(`Priority${letter}`)}
        </li>
      ))}
    </ul>
  )
}

const outline = (context: CanvasRenderingContext2D, x: number, y: number, size: number, radius: number) => {
  context.beginPath()
  context.moveTo(x + radius, y)
  context.arcTo(x + size, y, x + size, y + size, radius)
  context.arcTo(x + size, y + size, x, y + size, radius)
  context.arcTo(x, y + size, x, y, radius)
  context.arcTo(x, y, x + size, y, radius)
  context.closePath()
}

interface Props {
  cache: CacheState
  isWhole: boolean
  hasPriorities: boolean
}

// The pieces of a torrent: full, in part, empty, and where it is read. Without `isWhole` those of the cache, as large
// as there is room for.
export const CacheMap = memo(({ cache, isWhole, hasPriorities }: Props) => {
  const { t } = useTranslation()
  const { theme } = useTheme()
  const [box, width, boxHeight] = useWidth<HTMLDivElement>()
  const canvas = useRef<HTMLCanvasElement>(null)
  const ratio = Math.min(window.devicePixelRatio || 1, 2)
  const all = useMemo(() => cacheCells(cache, isWhole), [cache, isWhole])
  const room = isWhole ? 0 : Math.max(roomFor(cache), all.length)
  const { columns, size, gap } = useMemo(() => {
    if (!isWhole) return { ...fitCells(room, width, boxHeight), gap: GAP }
    return { ...SMALL, columns: Math.max(Math.floor((width + SMALL.gap) / (SMALL.size + SMALL.gap)), 1) }
  }, [isWhole, room, width, boxHeight])
  const step = size + gap
  const mostHeight = Math.min(MOST_HEIGHT, MOST_DOTS / Math.max(width * ratio, 1)) / ratio
  const cells = useMemo(() => {
    const joined = joinCells(all, Math.floor(mostHeight / step) * columns)
    // the room that is left in the cache, up to the end of the last line
    const free = isWhole ? 0 : Math.ceil(Math.min(room, joined.length + room - all.length) / columns) * columns
    return [...joined, ...Array.from({ length: Math.max(free - joined.length, 0) }, () => EMPTY)]
  }, [all, isWhole, room, mostHeight, step, columns])
  const height = Math.max(Math.ceil(cells.length / columns) * step - gap, 0)
  const drawnWidth = columns * step - gap

  useEffect(() => {
    const context = canvas.current?.getContext('2d')
    if (!canvas.current || !context || !width || !height) return
    const style = getComputedStyle(document.documentElement)
    const colour = (name: string) => style.getPropertyValue(name).trim()
    const [full, empty, reader, wanted, letter] = ['--accent', '--sunk', '--ink', '--soft', '--on'].map(colour)
    canvas.current.width = drawnWidth * ratio
    canvas.current.height = height * ratio
    try {
      context.scale(ratio, ratio)
      context.font = `600 ${Math.round(size * (isWhole ? 0.7 : 0.5))}px monospace`
      context.textAlign = 'center'
      context.textBaseline = 'middle'
      const radius = isWhole ? 2 : Math.round(size / 6)
      cells.forEach(({ filled, priority, isReader, isWanted }, index) => {
        const x = (index % columns) * step
        const y = Math.floor(index / columns) * step
        outline(context, x, y, size, radius)
        context.fillStyle = filled < 1 ? empty : full
        context.fill()
        if (filled > 0 && filled < 1) {
          const part = Math.ceil(size * filled)
          context.save()
          context.clip()
          context.fillStyle = full
          context.fillRect(x, y + size - part, size, part)
          context.restore()
        }
        if (isReader || (isWanted && filled < 1)) {
          context.lineWidth = isReader ? 3 : 1
          const inside = context.lineWidth / 2
          context.strokeStyle = isReader ? reader : wanted
          outline(context, x + inside, y + inside, size - 2 * inside, Math.max(radius - inside, 0))
          context.stroke()
        }
        if (hasPriorities && LETTERS[priority]) {
          context.fillStyle = filled > 0.5 ? letter : reader
          context.fillText(LETTERS[priority], x + size / 2, y + size / 2 + 1)
        }
      })
    } catch {
      // this browser does not want a canvas like that
    }
  }, [cells, columns, drawnWidth, hasPriorities, height, isWhole, ratio, size, step, theme, width])

  const picture = <canvas ref={canvas} role='img' aria-label={t('Cache')} style={{ width: drawnWidth, height }} />
  return isWhole ? (
    <div ref={box} className='map'>
      {picture}
    </div>
  ) : (
    <div className='map-room'>
      <div ref={box} className='map-near'>
        {picture}
      </div>
    </div>
  )
})

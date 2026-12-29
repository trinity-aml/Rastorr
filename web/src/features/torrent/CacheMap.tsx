import { memo, useEffect, useMemo, useRef } from 'react'
import { useTranslation } from 'react-i18next'

import { cacheCells, joinCells } from '~/lib/cacheMap'
import type { CacheState } from '~/lib/types'
import { useTheme } from '~/ui/theme'
import { useWidth } from '~/ui/useWidth'

const GAP = 3
// Browsers refuse a canvas that is too big, and the limit differs: Safari has 16 million dots for all
const MOST_DOTS = 8 * 1024 * 1024
const MOST_HEIGHT = 16000
// What the priorities of the server are called
const LETTERS = ['', '', 'H', 'R', 'N', 'A']

interface Props {
  cache: CacheState
  isWhole: boolean
  hasPriorities: boolean
}

// The pieces of a torrent: full, in part, empty, and where it is read
export const CacheMap = memo(({ cache, isWhole, hasPriorities }: Props) => {
  const { t } = useTranslation()
  const { theme } = useTheme()
  const [box, width] = useWidth<HTMLDivElement>()
  const canvas = useRef<HTMLCanvasElement>(null)
  const size = isWhole ? 14 : 20
  const step = size + GAP
  const ratio = Math.min(window.devicePixelRatio || 1, 2)
  const columns = Math.max(Math.floor((width + GAP) / step), 1)
  const mostHeight = Math.min(MOST_HEIGHT, MOST_DOTS / Math.max(width * ratio, 1)) / ratio
  const cells = useMemo(
    () => joinCells(cacheCells(cache, isWhole), Math.floor(mostHeight / step) * columns),
    [cache, isWhole, mostHeight, step, columns],
  )
  const height = Math.max(Math.ceil(cells.length / columns) * step - GAP, 0)

  useEffect(() => {
    const context = canvas.current?.getContext('2d')
    if (!canvas.current || !context || !width || !height) return
    const style = getComputedStyle(document.documentElement)
    const colour = (name: string) => style.getPropertyValue(name).trim()
    const [full, empty, reader, wanted, letter] = ['--accent', '--sunk', '--ink', '--soft', '--on'].map(colour)
    canvas.current.width = width * ratio
    canvas.current.height = height * ratio
    try {
      context.scale(ratio, ratio)
      context.font = `${Math.round(size * 0.65)}px monospace`
      context.textAlign = 'center'
      context.textBaseline = 'middle'
      cells.forEach(({ filled, priority, isReader, isWanted }, index) => {
        const x = (index % columns) * step
        const y = Math.floor(index / columns) * step
        context.fillStyle = empty
        context.fillRect(x, y, size, size)
        context.fillStyle = full
        const part = Math.ceil(size * filled)
        context.fillRect(x, y + size - part, size, part)
        if (isReader || (isWanted && filled < 1)) {
          context.lineWidth = isReader ? 3 : 1
          const inside = context.lineWidth / 2
          context.strokeStyle = isReader ? reader : wanted
          context.strokeRect(x + inside, y + inside, size - 2 * inside, size - 2 * inside)
        }
        if (hasPriorities && LETTERS[priority]) {
          context.fillStyle = filled > 0.5 ? letter : reader
          context.fillText(LETTERS[priority], x + size / 2, y + size / 2 + 1)
        }
      })
    } catch {
      // this browser does not want a canvas like that
    }
  }, [cells, columns, hasPriorities, height, ratio, size, step, theme, width])

  return (
    <div ref={box} className='map'>
      <canvas ref={canvas} role='img' aria-label={t('Cache')} style={{ width, height }} />
    </div>
  )
})

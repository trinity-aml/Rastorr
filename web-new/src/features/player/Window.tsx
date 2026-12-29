import { useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'

import { keepFocusIn, useFocusInside, useScrollLock } from '~/ui/Dialog'

// So much of the small window can always be seen
const EDGE = 80

interface Props {
  title: string
  // it fills the page, or is a small window over it that can be moved by its upper part and changed in size
  isSmall: boolean
  className: string
  children: ReactNode
  onKeyDown: (event: KeyboardEvent) => void
  onPointerMove: () => void
}

export const Window = ({ title, isSmall, className, children, onKeyDown, onPointerMove }: Props) => {
  const box = useFocusInside()
  useScrollLock(!isSmall)
  const [place, setPlace] = useState({ x: 0, y: 0 })
  const drag = useRef<{ x: number; y: number; left: number; top: number; width: number } | null>(null)

  const grab = (event: PointerEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement
    if (!isSmall || event.button || !target.closest('.player-top') || target.closest('button')) return
    const { left, top, width } = event.currentTarget.getBoundingClientRect()
    drag.current = {
      x: event.clientX - place.x,
      y: event.clientY - place.y,
      left: left - place.x,
      top: top - place.y,
      width,
    }
    event.currentTarget.setPointerCapture(event.pointerId)
  }
  const last = useRef('')
  const move = (event: PointerEvent) => {
    // browsers also say it when something moves below a mouse that stands still
    const now = `${event.clientX} ${event.clientY}`
    if (now !== last.current) onPointerMove()
    last.current = now
    if (!drag.current) return
    const { x, y, left, top, width } = drag.current
    const between = (value: number, least: number, most: number) => Math.min(Math.max(value, least), most)
    setPlace({
      x: between(event.clientX - x, EDGE - left - width, window.innerWidth - EDGE - left),
      y: between(event.clientY - y, -top, window.innerHeight - EDGE - top),
    })
  }
  const drop = () => {
    drag.current = null
  }

  return createPortal(
    <div
      ref={box}
      className={`player ${isSmall ? 'player-small' : ''} ${className}`}
      style={isSmall ? { transform: `translate(${place.x}px, ${place.y}px)` } : undefined}
      role='dialog'
      aria-modal={!isSmall}
      aria-label={title}
      tabIndex={-1}
      onPointerDown={grab}
      onPointerMove={move}
      onPointerUp={drop}
      onPointerCancel={drop}
      onKeyDown={event => {
        onKeyDown(event)
        if (!isSmall) keepFocusIn(box.current, event)
      }}
    >
      {children}
    </div>,
    document.body,
  )
}

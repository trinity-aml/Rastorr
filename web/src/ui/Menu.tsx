import { useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'

import { keepFocusIn, layerRoot, useFocusInside } from './Dialog'
import { Icon, type IconName } from './Icon'

export interface MenuItem {
  label: string
  icon?: IconName
  // a link, or something to do
  href?: string
  download?: string
  isNewTab?: boolean
  onClick?: () => void
  isBad?: boolean
  // makes it one of several to choose from
  isChecked?: boolean
  details?: string
}

const EDGE = 8

const Items = ({ items, anchor, onClose, label }: Omit<Props, 'items'> & { items: MenuItem[] } & Opened) => {
  const box = useFocusInside()
  const [place, setPlace] = useState<{ top: number; left: number }>()

  useLayoutEffect(() => {
    if (!box.current) return
    const button = anchor.getBoundingClientRect()
    const { offsetWidth: width, offsetHeight: height } = box.current
    const hasRoomBelow = button.bottom + height + EDGE < window.innerHeight
    const top = hasRoomBelow || button.top < height ? button.bottom + 4 : button.top - height - 4
    setPlace({
      top: Math.max(EDGE, Math.min(top, window.innerHeight - height - EDGE)),
      left: Math.max(EDGE, Math.min(button.right - width, window.innerWidth - width - EDGE)),
    })
  }, [anchor, box])

  const move = (event: KeyboardEvent) => {
    event.stopPropagation()
    if (event.key === 'Escape') onClose()
    keepFocusIn(box.current, event)
    const all = [...(box.current?.querySelectorAll<HTMLElement>('.menu-item') || [])]
    const now = all.indexOf(document.activeElement as HTMLElement)
    const next = { ArrowDown: now + 1, ArrowUp: now - 1, Home: 0, End: all.length - 1 }[event.key]
    if (next === undefined) return
    event.preventDefault()
    all[(next + all.length) % all.length]?.focus()
  }

  return createPortal(
    <div
      className='menu-veil'
      onClick={event => {
        // also a card around the button is a parent for React
        event.stopPropagation()
        onClose()
      }}
    >
      <div ref={box} className='menu' role='menu' aria-label={label} tabIndex={-1} style={place} onKeyDown={move}>
        {items.map(({ label: text, icon, href, download, isNewTab, onClick, isBad, isChecked, details }, index) => {
          const shared = {
            className: `menu-item ${isBad ? 'menu-item-bad' : ''}`,
            role: isChecked === undefined ? 'menuitem' : 'menuitemradio',
            'aria-checked': isChecked,
            'data-first': isChecked || (index === 0 && !items.some(item => item.isChecked)) || undefined,
          }
          const inside = (
            <>
              {isChecked !== undefined ? isChecked && <Icon name='check' /> : icon && <Icon name={icon} />}
              <span>
                {text}
                {details && <small>{details}</small>}
              </span>
            </>
          )
          return href ? (
            <a
              key={`${index}${text}`}
              {...shared}
              href={href}
              download={download}
              {...(isNewTab && { target: '_blank', rel: 'noreferrer' })}
            >
              {inside}
            </a>
          ) : (
            <button key={`${index}${text}`} type='button' {...shared} onClick={onClick}>
              {inside}
            </button>
          )
        })}
      </div>
    </div>,
    layerRoot(),
  )
}

interface Opened {
  anchor: HTMLElement
  onClose: () => void
}

type Entry = MenuItem | false | undefined | null | '' | 0

interface Props {
  label: string
  // what is false is left out; a function is asked when the menu is opened
  items: Entry[] | (() => Entry[])
  className?: string
  // what is on the button, three dots without
  children?: ReactNode
}

export const Menu = ({ label, items, className = 'round', children }: Props) => {
  const button = useRef<HTMLButtonElement>(null)
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)

  return (
    <>
      <button
        ref={button}
        type='button'
        className={className}
        title={label}
        aria-label={label}
        aria-haspopup='menu'
        aria-expanded={Boolean(anchor)}
        onClick={event => {
          event.stopPropagation()
          event.preventDefault()
          setAnchor(button.current)
        }}
      >
        {children || <Icon name='more' />}
      </button>
      {anchor && (
        <Items
          label={label}
          items={(typeof items === 'function' ? items() : items).filter((item): item is MenuItem => Boolean(item))}
          anchor={anchor}
          onClose={() => setAnchor(null)}
        />
      )}
    </>
  )
}

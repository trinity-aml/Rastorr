import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'

import { Icon } from './Icon'

const CAN_FOCUS =
  'a[href],button:not(:disabled),input:not(:disabled),select:not(:disabled),textarea:not(:disabled),[tabindex="0"]'

let locks = 0

// The page behind something does not scroll
export const useScrollLock = (isOn: boolean) => {
  useEffect(() => {
    if (!isOn) return undefined
    locks += 1
    document.documentElement.style.overflow = 'hidden'
    return () => {
      locks -= 1
      if (!locks) document.documentElement.style.overflow = ''
    }
  }, [isOn])
}

// The key Tab stays inside of a box
export const keepFocusIn = (box: HTMLElement | null, event: KeyboardEvent) => {
  if (event.key !== 'Tab' || !box) return
  const all = [...box.querySelectorAll<HTMLElement>(CAN_FOCUS)]
  const [first, last] = [all[0], all[all.length - 1]]
  const now = document.activeElement
  if (event.shiftKey ? now !== first && now !== box : now !== last) return
  event.preventDefault()
  ;(event.shiftKey ? last : first)?.focus()
}

// What is open over the page gets the focus, and gives it back in the end.
export const useFocusInside = () => {
  const box = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    if (!box.current?.contains(before)) {
      ;(box.current?.querySelector<HTMLElement>('[data-first]') || box.current)?.focus()
    }
    return () => before?.focus?.()
  }, [])
  return box
}

// Nothing else is seen while a part of the page fills the screen
export const layerRoot = () => document.fullscreenElement || document.body

interface Props {
  title: string
  onClose: () => void
  children?: ReactNode
  // the buttons below
  actions?: ReactNode
  width?: 'wide' | 'most'
}

export const Dialog = ({ title, onClose, children, actions, width }: Props) => {
  const { t } = useTranslation()
  const box = useFocusInside()
  useScrollLock(true)
  const id = useId()

  return createPortal(
    <div className='veil' onMouseDown={event => event.target === event.currentTarget && onClose()}>
      <div
        ref={box}
        className={`dialog ${width ? `dialog-${width}` : ''}`}
        role='dialog'
        aria-modal='true'
        aria-labelledby={id}
        tabIndex={-1}
        onKeyDown={event => {
          // also a dialog that was opened from this one is inside of it for React
          event.stopPropagation()
          if (event.key === 'Escape') onClose()
          keepFocusIn(box.current, event)
        }}
      >
        <div className='dialog-head'>
          <h2 id={id}>{title}</h2>
          <button type='button' className='round' aria-label={t('Close')} onClick={onClose}>
            <Icon name='close' />
          </button>
        </div>
        {children && <div className='dialog-body'>{children}</div>}
        {actions && <div className='dialog-foot'>{actions}</div>}
      </div>
    </div>,
    layerRoot(),
  )
}

interface QuestionProps {
  title: string
  text?: string
  // what the button says that does it
  action: string
  // so many seconds to think about it
  wait?: number
  onYes: () => void
  onClose: () => void
}

export const Question = ({ title, text, action, wait = 0, onYes, onClose }: QuestionProps) => {
  const { t } = useTranslation()
  const [left, setLeft] = useState(wait)
  useEffect(() => {
    if (!left) return undefined
    const timer = window.setTimeout(() => setLeft(left - 1), 1000)
    return () => window.clearTimeout(timer)
  }, [left])

  return (
    <Dialog
      title={title}
      onClose={onClose}
      actions={
        <>
          <button type='button' className='button' onClick={onClose} data-first>
            {t('Cancel')}
          </button>
          <button
            type='button'
            className='button button-bad'
            disabled={left > 0}
            onClick={() => {
              onClose()
              onYes()
            }}
          >
            {left ? `${action} (${left})` : action}
          </button>
        </>
      }
    >
      {text && <p>{text}</p>}
    </Dialog>
  )
}

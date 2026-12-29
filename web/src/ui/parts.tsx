import type { InputHTMLAttributes, KeyboardEvent, ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { Icon, type IconName } from './Icon'

interface RoundProps {
  icon: IconName
  label: string
  onClick: () => void
  isPressed?: boolean
  isDisabled?: boolean
}

// A button with nothing but an icon
export const Round = ({ icon, label, onClick, isPressed, isDisabled }: RoundProps) => (
  <button
    type='button'
    className='round'
    title={label}
    aria-label={label}
    aria-pressed={isPressed}
    disabled={isDisabled}
    onClick={onClick}
  >
    <Icon name={icon} />
  </button>
)

interface ToggleProps {
  label: ReactNode
  hint?: ReactNode
  isOn: boolean
  onChange: (isOn: boolean) => void
  isDisabled?: boolean
}

export const Toggle = ({ label, hint, isOn, onChange, isDisabled }: ToggleProps) => (
  <label className='option'>
    <span>
      {label}
      {hint && <small>{hint}</small>}
    </span>
    <input
      type='checkbox'
      role='switch'
      className='switch'
      checked={isOn}
      disabled={isDisabled}
      onChange={event => onChange(event.target.checked)}
    />
  </label>
)

interface TabsProps<T extends string> {
  label: string
  tabs: { id: T; name: string }[]
  open: T
  onOpen: (id: T) => void
}

export const Tabs = <T extends string>({ label, tabs, open, onOpen }: TabsProps<T>) => {
  const move = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = { ArrowLeft: -1, ArrowRight: 1 }[event.key]
    if (!step) return
    const next = (tabs.findIndex(({ id }) => id === open) + step + tabs.length) % tabs.length
    event.preventDefault()
    onOpen(tabs[next].id)
    ;(event.currentTarget.children[next] as HTMLElement).focus()
  }
  return (
    <div className='tabs' role='tablist' aria-label={label} onKeyDown={move}>
      {tabs.map(({ id, name }) => (
        <button
          key={id}
          type='button'
          className='tab'
          role='tab'
          aria-selected={id === open}
          tabIndex={id === open ? 0 : -1}
          onClick={() => onOpen(id)}
        >
          {name}
        </button>
      ))}
    </div>
  )
}

interface FindProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'onChange'> {
  label: string
  value: string
  onChange: (value: string) => void
}

export const Find = ({ label, value, onChange, className = '', ...others }: FindProps) => {
  const { t } = useTranslation()
  return (
    <div className={`find ${className}`}>
      <Icon name='search' />
      <input
        type='search'
        enterKeyHint='search'
        autoComplete='off'
        aria-label={label}
        placeholder={label}
        value={value}
        onChange={event => onChange(event.target.value)}
        {...others}
      />
      {value && <Round icon='close' label={t('Clear')} onClick={() => onChange('')} />}
    </div>
  )
}

export const Spinner = () => {
  const { t } = useTranslation()
  return <div className='spinner' role='status' aria-label={t('Loading')} />
}

interface FileProps {
  label: string
  accept: string
  file?: File
  isDisabled?: boolean
  onChange: (file?: File) => void
}

// The one of the browser speaks its own language and has a look of its own.
export const FileButton = ({ label, accept, file, isDisabled = false, onChange }: FileProps) => (
  <label className={`button button-file ${isDisabled ? 'button-off' : ''}`}>
    {file ? file.name : label}
    <input
      type='file'
      className='hidden-text'
      accept={accept}
      disabled={isDisabled}
      onChange={event => onChange(event.target.files?.[0])}
    />
  </label>
)

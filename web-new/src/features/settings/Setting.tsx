import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import type { Translate } from '~/lib/types'
import { Toggle } from '~/ui/parts'
import { changeOf, valueOf, type Form, type Values } from './form'

interface Base {
  // the field of the settings
  name: string
  // keys of texts, or names that are the same in all languages
  label: string
  hint?: string
  isPro?: boolean
  isShown?: (values: Values) => boolean
  isDisabled?: (values: Values) => boolean
}

export type Item = Base &
  (
    | { kind: 'switch'; isInverse?: boolean }
    | { kind: 'number'; unit?: string; min?: number; max?: number }
    | { kind: 'text'; placeholder?: string; type?: string; rows?: number }
    | { kind: 'choice'; options: { value: string | number | boolean; label: string }[] }
    | {
        kind: 'range'
        min: number
        max: number
        step?: number
        // what can be typed in
        least?: number
        most?: number
        read?: (value: unknown) => number
        write?: (value: number) => number
        describe: (value: number, values: Values, t: Translate) => string
      }
  )

interface RowProps {
  label: ReactNode
  hint?: ReactNode
  children: ReactNode
  // what takes much room is below
  isBelow?: boolean
}

export const Row = ({ label, hint, children, isBelow }: RowProps) => (
  <label className={`option ${isBelow ? 'option-below' : ''}`}>
    <span>
      {label}
      {hint && <small>{hint}</small>}
    </span>
    {children}
  </label>
)

const parse = (text: string) => {
  const tidy = text.trim().replace(',', '.')
  return tidy && Number.isFinite(Number(tidy)) ? Number(tidy) : undefined
}

interface NumberProps {
  label?: string
  value: number
  min?: number
  max?: number
  isDisabled?: boolean
  onChange: (value: number) => void
}

// Something else than a number can be there while it is typed in.
export const NumberInput = ({ label, value, min = 0, max = Infinity, isDisabled, onChange }: NumberProps) => {
  const [text, setText] = useState<string>()
  return (
    <input
      className='input input-number'
      inputMode='decimal'
      autoComplete='off'
      aria-label={label}
      disabled={isDisabled}
      value={text ?? value}
      onChange={event => {
        setText(event.target.value)
        const number = parse(event.target.value)
        if (number !== undefined && number >= min && number <= max) onChange(number)
      }}
      onBlur={() => {
        const number = parse(text ?? '')
        if (number !== undefined) onChange(Math.min(Math.max(number, min), max))
        setText(undefined)
      }}
    />
  )
}

export const Setting = ({ item, form, isPro }: { item: Item; form: Form; isPro: boolean }) => {
  const { t } = useTranslation()
  const { values } = form
  if (item.isShown && !item.isShown(values)) return null
  const value = valueOf(values, item.name)
  const isDisabled = item.isDisabled?.(values)
  const change = (next: unknown) => form.change(changeOf(values, item.name, next))
  const label = t(item.label)
  const hint = item.hint && t(item.hint)

  switch (item.kind) {
    case 'switch':
      return (
        <Toggle
          label={label}
          hint={hint}
          isOn={item.isInverse ? !value : Boolean(value)}
          isDisabled={isDisabled}
          onChange={isOn => change(item.isInverse ? !isOn : isOn)}
        />
      )
    case 'number':
      return (
        <Row label={label} hint={hint}>
          <span className='option-number'>
            <NumberInput
              value={Number(value) || 0}
              min={item.min}
              max={item.max}
              isDisabled={isDisabled}
              onChange={change}
            />
            {item.unit && <small>{t(item.unit)}</small>}
          </span>
        </Row>
      )
    case 'text':
      return (
        <Row label={label} hint={hint} isBelow>
          {item.rows ? (
            <textarea
              className='input'
              rows={item.rows}
              value={String(value ?? '')}
              disabled={isDisabled}
              onChange={event => change(event.target.value)}
            />
          ) : (
            <input
              className='input'
              type={item.type}
              value={String(value ?? '')}
              placeholder={item.placeholder}
              disabled={isDisabled}
              onChange={event => change(event.target.value)}
            />
          )}
        </Row>
      )
    case 'choice': {
      const index = item.options.findIndex(option => option.value === value)
      return (
        <Row label={label} hint={hint}>
          <select
            className='input input-choice'
            value={Math.max(index, 0)}
            disabled={isDisabled}
            onChange={event => change(item.options[Number(event.target.value)].value)}
          >
            {item.options.map((option, number) => (
              <option key={option.label} value={number}>
                {t(option.label)}
              </option>
            ))}
          </select>
        </Row>
      )
    }
    case 'range': {
      const { min, max, step = 1, least = min, most = max, read = Number, write = Number, describe } = item
      const number = read(value ?? 0)
      const set = (next: number) => change(write(next))
      return (
        <div className='option'>
          <span>
            {label}
            <small>{describe(number, values, t)}</small>
          </span>
          <span className='option-range'>
            <input
              type='range'
              aria-label={label}
              aria-valuetext={describe(number, values, t)}
              min={min}
              max={max}
              step={step}
              value={number}
              onChange={event => set(Number(event.target.value))}
            />
            {isPro && (
              <NumberInput
                label={label}
                value={number}
                min={least}
                max={most}
                onChange={next => set(Math.round(next / step) * step)}
              />
            )}
          </span>
        </div>
      )
    }
  }
}

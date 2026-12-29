import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { get, post, urls } from '~/lib/api'

interface Answer {
  // what the server writes
  level: string
  subsystems?: string[]
  entries?: { time: string; level: string; line: string }[]
}

const LEVELS = ['debug', 'info', 'warn', 'error']
const MOST = 500

interface ChoiceProps {
  label: string
  value: string
  onChange: (value: string) => void
  children: ReactNode
}

const Choice = ({ label, value, onChange, children }: ChoiceProps) => (
  <label className='field'>
    <span>{label}</span>
    <select className='input' value={value} onChange={event => onChange(event.target.value)}>
      {children}
    </select>
  </label>
)

const levels = LEVELS.map(level => (
  <option key={level} value={level}>
    {level}
  </option>
))

export const Log = () => {
  const { t } = useTranslation()
  const [level, setLevel] = useState('debug')
  const [part, setPart] = useState('')
  const [text, setText] = useState('')
  const [failure, setFailure] = useState('')
  const lines = useRef<HTMLPreElement>(null)
  // Whether the newest line is in view: then it stays there when lines are added
  const isAtEnd = useRef(true)

  const { data, refetch } = useQuery({
    queryKey: ['logs', level, part, text],
    queryFn: ({ signal }) => get<Answer>(urls.logs(), { level, sub: part, q: text, limit: MOST }, signal),
    refetchInterval: 2000,
    placeholderData: keepPreviousData,
    retry: 1,
  })
  const entries = data?.entries || []
  const newest = entries[entries.length - 1]?.time

  useEffect(() => {
    if (lines.current && isAtEnd.current) lines.current.scrollTop = lines.current.scrollHeight
  }, [newest, entries.length])

  const changeLevel = async (value: string) => {
    setFailure('')
    try {
      await post(`${urls.logs()}/level`, { level: value })
      await refetch()
    } catch (error) {
      setFailure((error as Error).message || t('Error'))
    }
  }

  return (
    <section className='box' aria-label={t('Logs.Title')}>
      <div className='log-choice'>
        <Choice label={t('Logs.Show')} value={level} onChange={setLevel}>
          {levels}
        </Choice>
        <Choice label={t('Logs.Part')} value={part} onChange={setPart}>
          <option value=''>{t('All')}</option>
          {[...new Set([...(data?.subsystems || []), part])].filter(Boolean).map(name => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </Choice>
        <label className='field'>
          <span>{t('Logs.Search')}</span>
          <input className='input' value={text} onChange={event => setText(event.target.value)} />
        </label>
        {data && (
          <Choice label={t('Logs.Write')} value={data.level} onChange={value => void changeLevel(value)}>
            {levels}
            <option value='none'>{t('Logs.Nothing')}</option>
          </Choice>
        )}
      </div>
      <small>{t('Logs.WriteHint')}</small>
      {failure && (
        <p className='note note-bad' role='alert'>
          {failure}
        </p>
      )}
      <pre
        ref={lines}
        className='raw log'
        tabIndex={0}
        aria-label={t('Logs.Title')}
        onScroll={({ currentTarget: { scrollTop, scrollHeight, clientHeight } }) => {
          isAtEnd.current = scrollHeight - scrollTop - clientHeight < 30
        }}
      >
        {data && !entries.length && t('Logs.Empty')}
        {entries.map((entry, index) => (
          <div key={`${entry.time}:${index}`} className={`log-${entry.level}`}>
            {entry.line}
          </div>
        ))}
      </pre>
      <a className='button' href={`${urls.logs()}/download`}>
        {t('Download')}
      </a>
    </section>
  )
}

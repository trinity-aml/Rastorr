import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { ApiError, get, post, urls } from '~/lib/api'
import { Spinner, Toggle } from '~/ui/parts'
import { createStore } from '~/ui/store'
import { Row } from './Setting'

interface Lists {
  whitelist: string
  blacklist: string
  referers: string
  default_referers_enabled: boolean
}

interface Answer extends Partial<Lists> {
  default_referers?: string[]
  warnings?: { list: string; line?: number; code: string }[]
  read_only?: boolean
}

const WAF = ['waf']

// What was changed and not saved yet
export const changedLists = createStore<Partial<Lists>>({})

// Who may use the server. These lists are saved with a button of their own.
export const Access = () => {
  const { t } = useTranslation()
  const client = useQueryClient()
  const { data, error, refetch } = useQuery({
    queryKey: WAF,
    queryFn: ({ signal }) => get<Answer>(urls.waf(), undefined, signal),
    retry: false,
  })
  const changes = changedLists.use()
  const [message, setMessage] = useState<{ isGood: boolean; text: string }>()
  const [isSaving, setIsSaving] = useState(false)
  const [isRefused, setIsRefused] = useState(false)

  if (error) {
    return (
      <>
        <p className='note note-bad' role='alert'>
          {error.message || t('WAF.LoadFailed')}
        </p>
        <button type='button' className='button' onClick={() => void refetch()}>
          {t('WAF.Retry')}
        </button>
      </>
    )
  }
  if (!data) return <Spinner />

  const known: Lists = {
    whitelist: data.whitelist || '',
    blacklist: data.blacklist || '',
    referers: data.referers || '',
    // servers without the switch always use the list
    default_referers_enabled: data.default_referers_enabled ?? true,
  }
  const lists = { ...known, ...changes }
  const isReadOnly = isRefused || Boolean(data.read_only)
  const hasChanges = (Object.keys(known) as (keyof Lists)[]).some(name => lists[name] !== known[name])
  const change = (more: Partial<Lists>) => changedLists.set({ ...changes, ...more })

  const save = async () => {
    setIsSaving(true)
    setMessage(undefined)
    try {
      client.setQueryData(WAF, await post<Answer>(urls.waf(), lists))
      // what was typed in meanwhile is not saved yet
      const isLater = ([name, value]: [string, unknown]) => value !== lists[name as keyof Lists]
      changedLists.set(Object.fromEntries(Object.entries(changedLists.get()).filter(isLater)))
      setMessage({ isGood: true, text: t('WAF.Saved') })
    } catch (failure) {
      const isForbidden = failure instanceof ApiError && failure.status === 403
      setIsRefused(isForbidden)
      const said = (failure as Error).message || t('WAF.SaveFailed')
      setMessage({ isGood: false, text: isForbidden ? t('WAF.ReadOnlyHint') : said })
    }
    setIsSaving(false)
  }

  const list = (name: 'whitelist' | 'blacklist' | 'referers', label: string, hint: string) => (
    <Row label={t(label)} hint={t(hint)} isBelow>
      <textarea
        className='input input-code'
        rows={4}
        spellCheck={false}
        value={lists[name]}
        disabled={isReadOnly}
        onChange={event => change({ [name]: event.target.value })}
      />
    </Row>
  )

  return (
    <>
      <p className='soft'>{t('WAF.Subtitle')}</p>
      <p className='soft'>{t('WAF.IPRulesHint')}</p>
      <p className='soft'>{t('WAF.StorageHint')}</p>
      {isReadOnly && (
        <p className='note' role='status'>
          {t('WAF.ReadOnlyHint')}
        </p>
      )}
      {list('whitelist', 'WAF.Whitelist', 'WAF.WhitelistHint')}
      {list('blacklist', 'WAF.Blacklist', 'WAF.BlacklistHint')}
      <h3>{t('WAF.ReferersSection')}</h3>
      <p className='soft'>{t('WAF.ReferersHint')}</p>
      <Toggle
        label={t('WAF.DefaultReferers')}
        hint={
          <>
            {t('WAF.DefaultReferersHint')} <code>{(data.default_referers || []).join(', ')}</code>
          </>
        }
        isOn={lists.default_referers_enabled}
        isDisabled={isReadOnly}
        onChange={isOn => change({ default_referers_enabled: isOn })}
      />
      {list('referers', 'WAF.Referers', 'WAF.ReferersFieldHint')}

      {Boolean(data.warnings?.length) && (
        <div className='note note-bad' role='alert'>
          {t('WAF.Warnings')}
          <ul>
            {data.warnings!.map(({ list: name, line, code }) => (
              <li key={`${name} ${line} ${code}`}>
                {t(line ? 'WAF.WarningMessage' : 'WAF.WarningMessageNoLine', {
                  list: t(`WAF.Lists.${name}`),
                  line,
                  reason: t(`WAF.WarningCodes.${code}`),
                })}
              </li>
            ))}
          </ul>
        </div>
      )}
      <div className='row'>
        <button
          type='button'
          className='button button-main'
          disabled={isSaving || isReadOnly || !hasChanges}
          onClick={() => void save()}
        >
          {t('WAF.SaveLists')}
        </button>
        {message && (
          <span role='status' className={message.isGood ? 'good' : 'bad'}>
            {message.text}
          </span>
        )}
      </div>
    </>
  )
}

import { useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { post, urls } from '~/lib/api'
import { SETTINGS, useSettings } from '~/lib/torrents'
import { Row } from './Setting'

type Kind = 'json' | 'bbolt'

// Where the server keeps its settings and what was viewed. That is saved with a button of its own.
export const Storage = () => {
  const { t } = useTranslation()
  const client = useQueryClient()
  const known = useSettings()
  const [chosen, setChosen] = useState<{ settings?: Kind; viewed?: Kind }>({})
  const [message, setMessage] = useState<{ isGood: boolean; text: string }>()
  const kindOf = (isJson: unknown): Kind => (isJson ? 'json' : 'bbolt')
  const kinds = { settings: kindOf(known?.StoreSettingsInJson), viewed: kindOf(known?.StoreViewedInJson), ...chosen }

  const save = async () => {
    setMessage(undefined)
    try {
      const { status, error } = await post<{ status?: string; error?: string }>(urls.storage(), kinds)
      if (status !== 'ok') throw new Error(error)
      await client.invalidateQueries({ queryKey: SETTINGS })
      setChosen({})
      setMessage({ isGood: true, text: t('SettingsDialog.StorageSettingsSaved') })
    } catch (error) {
      setMessage({ isGood: false, text: `${t('SettingsDialog.SaveError')}${(error as Error).message}` })
    }
  }

  const choice = (name: 'settings' | 'viewed', label: string, hint: string) => (
    <Row label={t(label)} hint={t(hint)}>
      <select
        className='input input-choice'
        value={kinds[name]}
        onChange={event => setChosen({ ...chosen, [name]: event.target.value })}
      >
        <option value='json'>
          {t('SettingsDialog.JsonFile')} ({name}.json)
        </option>
        <option value='bbolt'>{t('SettingsDialog.BBoltDatabase')} (config.db)</option>
      </select>
    </Row>
  )

  return (
    <>
      {choice('settings', 'SettingsDialog.SettingsStorage', 'SettingsDialog.SettingsStorageHint')}
      {choice('viewed', 'SettingsDialog.ViewedHistoryStorage', 'SettingsDialog.ViewedStorageHint')}
      <div className='row'>
        <button type='button' className='button' onClick={() => void save()}>
          {t('SettingsDialog.SaveStorageSettings')}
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

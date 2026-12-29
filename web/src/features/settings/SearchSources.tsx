import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { post, urls } from '~/lib/api'
import { formatMoment, formatNumber } from '~/lib/format'
import { useRutor } from '~/lib/rutor'
import { useStored } from '~/lib/stored'
import { useSettings } from '~/lib/torrents'
import type { TorznabServer } from '~/lib/types'
import { Round, Toggle } from '~/ui/parts'
import type { Form } from './form'
import { Row } from './Setting'

// Asks the server whether it can reach something
const Test = ({
  url,
  host,
  keyText,
  isPossible,
}: {
  url: string
  host: string
  keyText: string
  isPossible: boolean
}) => {
  const { t } = useTranslation()
  const [isBusy, setIsBusy] = useState(false)
  const [answer, setAnswer] = useState<{ isGood: boolean; text: string }>()
  const test = async () => {
    setIsBusy(true)
    setAnswer(undefined)
    try {
      const { success, error } = await post<{ success: boolean; error?: string }>(url, { host, key: keyText })
      setAnswer({ isGood: success, text: success ? t('Torznab.ConnectionSuccessful') : error || t('Error') })
    } catch (error) {
      setAnswer({ isGood: false, text: (error as Error).message || t('Error') })
    }
    setIsBusy(false)
  }
  return (
    <>
      <button type='button' className='button' disabled={!isPossible || isBusy} onClick={() => void test()}>
        {t('Torznab.Test')}
      </button>
      {answer && (
        <span role='status' className={answer.isGood ? 'good' : 'bad'}>
          {answer.text}
        </span>
      )}
    </>
  )
}

const EMPTY = { Host: '', Key: '', Name: '', Categories: '', CatType: 'default' }

type Server = TorznabServer & { CatType?: string }

const categoriesOf = ({ CatType: type, Categories: list }: Server) => {
  if (type === 'manual') return list || 'Torznab.LabelAll'
  return type === 'all' ? 'Torznab.LabelAll' : '5000,2000'
}

export const Torznab = ({ form: { values, change } }: { form: Form }) => {
  const { t } = useTranslation()
  const [isPro] = useStored('isProMode', false)
  const [fresh, setFresh] = useState(EMPTY)
  const servers = (values.TorznabUrls as Server[] | null) || []
  const isOn = Boolean(values.EnableTorznabSearch)
  const isReady = Boolean(fresh.Host && fresh.Key)
  const field = (name: keyof typeof EMPTY, label: string, placeholder = '', hint = '') => (
    <label className='field'>
      <span>{t(label)}</span>
      <input
        className='input'
        value={fresh[name]}
        placeholder={placeholder}
        onChange={event => setFresh({ ...fresh, [name]: event.target.value })}
      />
      {hint && <small>{t(hint)}</small>}
    </label>
  )

  return (
    <>
      <Toggle
        label={t('Torznab.EnableTorznabSearch')}
        hint={t('Torznab.EnableSearchViaTorznab')}
        isOn={isOn}
        onChange={isNowOn => change({ EnableTorznabSearch: isNowOn })}
      />
      {isOn && (
        <div className='inset'>
          {servers.map((server, index) => (
            <div key={`${server.Host} ${server.Key}`} className='inset-row'>
              <span>
                <b>{server.Name || server.Host}</b>
                <small>
                  {[
                    server.Name && server.Host,
                    `${t('Category')}: ${t(categoriesOf(server))}`,
                    `${t('Torznab.APIKey')}: ${server.Key.slice(0, 5)}…`,
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                </small>
              </span>
              <Round
                icon='trash'
                label={`${server.Name || server.Host}: ${t('Delete')}`}
                onClick={() => change({ TorznabUrls: servers.filter((_, other) => other !== index) })}
              />
            </div>
          ))}
          {field('Host', 'Torznab.TorznabHostURL', 'http://localhost:9117/torznab/api', 'Torznab.TorznabHostURLHint')}
          {field('Key', 'Torznab.APIKey')}
          {field('Name', 'Torznab.NameOptional')}
          {isPro && (
            <label className='field'>
              <span>{t('Torznab.SelectCategoryType')}</span>
              <select
                className='input'
                value={fresh.CatType}
                onChange={event => setFresh({ ...fresh, CatType: event.target.value })}
              >
                <option value='default'>{t('Torznab.LabelDefault')}</option>
                <option value='manual'>{t('Torznab.LabelManual')}</option>
                <option value='all'>{t('Torznab.LabelAll')}</option>
              </select>
            </label>
          )}
          {isPro && fresh.CatType === 'manual' && field('Categories', 'Torznab.Category', '5000,2000')}
          <div className='row'>
            <button
              type='button'
              className='button button-main'
              disabled={!isReady}
              onClick={() => {
                change({ TorznabUrls: [...servers, fresh] })
                setFresh(EMPTY)
              }}
            >
              {t('Torznab.AddServer')}
            </button>
            <Test
              key={`${fresh.Host} ${fresh.Key}`}
              url={urls.torznabTest()}
              host={fresh.Host}
              keyText={fresh.Key}
              isPossible={isReady}
            />
          </div>
        </div>
      )}
    </>
  )
}

// How the server gets on with the list, so that a wrong address is noticed
const RutorState = () => {
  const { t } = useTranslation()
  const { rutor } = useRutor(true)
  if (!rutor?.enabled) return null
  const { loading, torrents, complete, updated, fallback, error } = rutor
  if (!torrents) {
    return (
      <p role='status' className={loading ? '' : 'bad'}>
        {loading ? t('RutorLoading') : t('RutorUnavailable', { error })}
      </p>
    )
  }
  return (
    <div role='status'>
      <p>{t('RutorCount', { number: formatNumber(torrents), date: updated ? formatMoment(updated) : '–' })}</p>
      {!complete && <p className='bad'>{t('RutorDamaged')}</p>}
      {loading ? (
        <p>{t('RutorUpdating')}</p>
      ) : (
        error && <p className='bad'>{t(fallback ? 'RutorFallback' : 'RutorNotUpdated', { error })}</p>
      )}
    </div>
  )
}

export const Rutor = ({ form: { values, change } }: { form: Form }) => {
  const { t } = useTranslation()
  const isSaved = Boolean(useSettings()?.EnableRutorSearch)
  const isOn = Boolean(values.EnableRutorSearch)
  return (
    <>
      <Toggle
        label={t('SettingsDialog.EnableRutorSearch')}
        hint={t('SettingsDialog.EnableRutorSearchHint')}
        isOn={isOn}
        onChange={isNowOn => change({ EnableRutorSearch: isNowOn })}
      />
      {isOn && (
        <div className='inset'>
          <Row label={t('RutorListURL')} hint={t('RutorListURLHint')} isBelow>
            <input
              className='input'
              inputMode='url'
              autoCapitalize='off'
              autoComplete='off'
              spellCheck={false}
              placeholder='http://yourrutorbase.com/rutor.ls'
              value={String(values.RutorListURL || '')}
              onChange={event => change({ RutorListURL: event.target.value })}
            />
          </Row>
          {isSaved && <RutorState />}
        </div>
      )}
    </>
  )
}

export const JacRed = ({ form: { values, change } }: { form: Form }) => {
  const { t } = useTranslation()
  const isOn = Boolean(values.EnableJacRedSearch)
  const host = String(values.JacRedUrl || '')
  const key = String(values.JacRedKey || '')
  return (
    <>
      <Toggle
        label={t('JacRed.EnableJacRedSearch')}
        hint={t('JacRed.EnableSearchViaJacRed')}
        isOn={isOn}
        onChange={isNowOn => change({ EnableJacRedSearch: isNowOn })}
      />
      {isOn && (
        <div className='inset'>
          <Row label={t('JacRed.JacRedHostURL')} isBelow>
            <input
              className='input'
              type='url'
              placeholder='http://127.0.0.1:9117'
              value={host}
              onChange={event => change({ JacRedUrl: event.target.value })}
            />
          </Row>
          <Row label={t('JacRed.APIKeyOptional')} isBelow>
            <input className='input' value={key} onChange={event => change({ JacRedKey: event.target.value })} />
          </Row>
          <div className='row'>
            <Test key={`${host} ${key}`} url={urls.jacredTest()} host={host} keyText={key} isPossible={Boolean(host)} />
          </div>
        </div>
      )}
    </>
  )
}

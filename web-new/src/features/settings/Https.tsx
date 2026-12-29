import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { get, post, urls } from '~/lib/api'
import { formatDate } from '~/lib/format'
import { SETTINGS } from '~/lib/torrents'
import { Row } from './Setting'

interface SslStatus {
  enabled: boolean
  port?: number
  http_port?: number
  http_enabled?: boolean
  http_media?: boolean
  force_https?: boolean
  read_only?: boolean
  cert_from_flags?: boolean
  cert: {
    source: 'none' | 'self-signed' | 'uploaded' | 'user'
    subject?: string
    issuer?: string
    not_after?: string
    dns_names?: string[]
    ips?: string[]
    trusted?: boolean
    cert_file?: string
    key_file?: string
    error?: string
  }
}

const SSL = ['ssl']
const SOON = 30 * 24 * 60 * 60 * 1000

export const useSsl = () =>
  useQuery({
    queryKey: SSL,
    queryFn: () => get<SslStatus>(urls.ssl('status')).catch(() => null),
    staleTime: 60_000,
  }).data

const modeOf = (status: SslStatus) => {
  if (!status.http_enabled) return 'HTTPSSettings.ModeHTTPSOnly'
  if (status.http_media) return 'HTTPSSettings.ModeHTTPMedia'
  return status.force_https ? 'HTTPSSettings.ModeForceHTTPS' : 'HTTPSSettings.ModeBoth'
}

interface ChooseProps {
  label: string
  accept: string
  file?: File
  isDisabled: boolean
  onChange: (file?: File) => void
}

const ChooseFile = ({ label, accept, file, isDisabled, onChange }: ChooseProps) => (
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

// The certificate of the server. Changes apply at once; the mode and the ports are flags of the start.
export const Https = () => {
  const { t } = useTranslation()
  const client = useQueryClient()
  const status = useSsl()
  const [isBusy, setIsBusy] = useState(false)
  const [message, setMessage] = useState<{ isGood: boolean; text: string }>()
  const [cert, setCert] = useState<File>()
  const [key, setKey] = useState<File>()
  const [typed, setTyped] = useState<{ cert?: string; key?: string }>({})
  if (!status?.enabled) return null

  const run = async (action: string, done: string, body?: unknown) => {
    setIsBusy(true)
    setMessage(undefined)
    try {
      client.setQueryData(SSL, await post<SslStatus>(urls.ssl(action), body))
      // the paths are settings too
      void client.invalidateQueries({ queryKey: SETTINGS })
      setTyped({})
      setCert(undefined)
      setKey(undefined)
      setMessage({ isGood: true, text: t(done) })
    } catch (error) {
      setMessage({ isGood: false, text: (error as Error).message || t('Error') })
    }
    setIsBusy(false)
  }

  const { cert: used } = status
  const isSelfSigned = used.source === 'self-signed'
  const isOwn = used.source === 'user'
  const paths = {
    cert: typed.cert ?? ((isOwn && used.cert_file) || ''),
    key: typed.key ?? ((isOwn && used.key_file) || ''),
  }
  const expires = used.not_after ? new Date(used.not_after) : undefined
  const isEnding = Boolean(expires && expires.getTime() - Date.now() < SOON)
  const isLocked = isBusy || Boolean(status.read_only || status.cert_from_flags)
  const { protocol, hostname } = window.location
  const isOpen = protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]'].includes(hostname)
  const facts = [
    ['Mode', t(modeOf(status), { port: status.port, httpPort: status.http_port })],
    ['Certificate', t(`HTTPSSettings.Source.${used.source}`)],
    ['Subject', used.subject],
    ['Issuer', !isSelfSigned && used.issuer],
    ['ValidUntil', expires && formatDate(expires)],
    ['Trusted', used.source !== 'none' && t(used.trusted ? 'HTTPSSettings.Yes' : 'HTTPSSettings.No')],
    ['Names', [...(used.dns_names || []), ...(used.ips || [])].join(', ')],
    ['CertFileInUse', used.cert_file],
    ['KeyFileInUse', used.key_file],
  ].filter(([, value]) => value) as [string, string][]

  return (
    <>
      <dl className='facts'>
        {facts.map(([name, value]) => (
          <div key={name}>
            <dt>{t(`HTTPSSettings.${name}`)}</dt>
            <dd className={name === 'ValidUntil' && isEnding ? 'bad' : ''}>{value}</dd>
          </div>
        ))}
      </dl>
      {used.error && <p className='note note-bad'>{used.error}</p>}
      <p className='soft'>{t('HTTPSSettings.ModeHint')}</p>
      {isSelfSigned && <p className='soft'>{t('HTTPSSettings.SelfSignedHint')}</p>}
      {status.cert_from_flags && <p className='note'>{t('HTTPSSettings.FromFlagsHint')}</p>}
      <div className='row'>
        {used.source !== 'none' && (
          <a className='button' href={urls.ssl('cert')} download>
            {t('HTTPSSettings.Download')}
          </a>
        )}
        <button
          type='button'
          className='button'
          disabled={isLocked}
          onClick={() =>
            void (isSelfSigned
              ? run('regenerate', 'HTTPSSettings.Regenerated')
              : run('selfsigned', 'HTTPSSettings.SwitchedToSelfSigned'))
          }
        >
          {t(isSelfSigned ? 'HTTPSSettings.Regenerate' : 'HTTPSSettings.UseSelfSigned')}
        </button>
      </div>
      {message && (
        <p role='status' className={message.isGood ? 'good' : 'bad'}>
          {message.text}
        </p>
      )}

      <h3>{t('HTTPSSettings.Upload')}</h3>
      <p className='soft'>{t('HTTPSSettings.UploadHint')}</p>
      {isOpen && <p className='note note-bad'>{t('HTTPSSettings.PlainHTTPWarning')}</p>}
      <div className='row'>
        <ChooseFile
          label={t('HTTPSSettings.ChooseCert')}
          accept='.pem,.crt,.cer'
          file={cert}
          isDisabled={isLocked}
          onChange={setCert}
        />
        <ChooseFile
          label={t('HTTPSSettings.ChooseKey')}
          accept='.pem,.key'
          file={key}
          isDisabled={isLocked}
          onChange={setKey}
        />
        <button
          type='button'
          className='button button-main'
          disabled={isLocked || !cert || !key}
          onClick={() => {
            const form = new FormData()
            form.append('cert', cert!)
            form.append('key', key!)
            void run('upload', 'HTTPSSettings.Uploaded', form)
          }}
        >
          {t('HTTPSSettings.Upload')}
        </button>
      </div>

      <p className='soft'>{t('HTTPSSettings.PathsHint')}</p>
      <Row label={t('HTTPSSettings.CertPath')} isBelow>
        <input
          className='input'
          placeholder={t('HTTPSSettings.CertPathExample')}
          value={paths.cert}
          disabled={isLocked}
          onChange={event => setTyped({ ...typed, cert: event.target.value })}
        />
      </Row>
      <Row label={t('HTTPSSettings.KeyPath')} isBelow>
        <input
          className='input'
          placeholder={t('HTTPSSettings.KeyPathExample')}
          value={paths.key}
          disabled={isLocked}
          onChange={event => setTyped({ ...typed, key: event.target.value })}
        />
      </Row>
      <div className='row'>
        <button
          type='button'
          className='button button-main'
          disabled={isLocked || !paths.cert || !paths.key}
          onClick={() => void run('paths', 'HTTPSSettings.PathsApplied', paths)}
        >
          {t('HTTPSSettings.UsePaths')}
        </button>
      </div>
    </>
  )
}

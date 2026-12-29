import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { urls } from '~/lib/api'
import { formatSpeed } from '~/lib/format'
import { useTorrents, useVersion } from '~/lib/torrents'
import { Question } from '~/ui/Dialog'
import { Icon, type IconName } from '~/ui/Icon'
import { address } from '~/ui/router'
import { toast } from '~/ui/toast'
import { About } from './About'
import { LibraryFiles } from './LibraryFiles'
import { Log } from './Log'
import { useRuntime } from './runtime'
import { SpeedTest } from './SpeedTest'
import { Status } from './Status'
import './server.css'

const PARTS: Record<string, { name: string; icon: IconName; view: () => ReactNode }> = {
  status: { name: 'ServerStatus', icon: 'server', view: () => <Status /> },
  log: { name: 'Logs.Title', icon: 'log', view: () => <Log /> },
  library: { name: 'LibraryFiles', icon: 'library', view: () => <LibraryFiles /> },
  about: { name: 'About', icon: 'info', view: () => <About /> },
}

const Now = () => {
  const { t } = useTranslation()
  const runtime = useRuntime()
  const [isAsked, setIsAsked] = useState(false)
  const { bt = {}, shutdown_enabled: canTurnOff } = runtime || {}

  return (
    <section className='box' aria-label={t('NowOnServer')}>
      <h2>{t('NowOnServer')}</h2>
      <div className='numbers'>
        <div>
          <b>{bt.active_streams || 0}</b>
          {t('ActiveStreams')}
        </div>
        <div>
          <b>{formatSpeed(bt.download_speed)}</b>
          {t('DownloadSpeed')}
        </div>
        <div>
          <b>{formatSpeed(bt.upload_speed)}</b>
          {t('UploadSpeed')}
        </div>
      </div>
      {Object.entries(PARTS).map(([id, { name, icon }]) => (
        <a key={id} className='option server-link' href={address('server', id)}>
          <Icon name={icon} />
          <span>{t(name)}</span>
          <Icon name='next' />
        </a>
      ))}
      {/* it is not with --disable-shutdown */}
      {canTurnOff !== false && (
        <button type='button' className='option server-link' onClick={() => setIsAsked(true)}>
          <Icon name='power' />
          <span>{t('CloseServer')}</span>
        </button>
      )}
      {isAsked && (
        <Question
          title={t('CloseServer?')}
          action={t('TurnOff')}
          wait={5}
          onClose={() => setIsAsked(false)}
          onYes={() =>
            void fetch(urls.shutdown()).then(
              answer => !answer.ok && toast(t('ActionFailed')),
              // it may be gone before it answers
              () => {},
            )
          }
        />
      )}
    </section>
  )
}

export const Server = ({ part = '' }: { part?: string }) => {
  const { t } = useTranslation()
  const { isOffline } = useTorrents()
  const version = useVersion()
  const open = PARTS[part]

  if (open) {
    return (
      <>
        <div className='server-head'>
          <a className='round' href={address('server')} title={t('Server')} aria-label={t('Server')}>
            <Icon name='back' />
          </a>
          <h1>{t(open.name)}</h1>
        </div>
        <div className='stack'>{open.view()}</div>
      </>
    )
  }

  return (
    <>
      <div className='server-head'>
        <h1>{t(isOffline ? 'NoServer' : 'ServerWorks')}</h1>
        <small>{version}</small>
      </div>
      <div className='duo'>
        <SpeedTest />
        <Now />
      </div>
    </>
  )
}

import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { brand } from '~/brand'
import { urls } from '~/lib/api'
import { formatSpeed } from '~/lib/format'
import { useTorrents, useVersion } from '~/lib/torrents'
import { Question } from '~/ui/Dialog'
import { Icon, type IconName } from '~/ui/Icon'
import { Mark } from '~/ui/Mark'
import { address } from '~/ui/router'
import { toast } from '~/ui/toast'
import { About } from './About'
import { LibraryFiles } from './LibraryFiles'
import { Log } from './Log'
import { useRuntime, type Runtime } from './runtime'
import { SpeedTest } from './SpeedTest'
import { Status } from './Status'
import './server.css'

const PARTS: Record<string, { name: string; icon: IconName; view: () => ReactNode }> = {
  status: { name: 'ServerStatus', icon: 'server', view: () => <Status /> },
  log: { name: 'Logs.Title', icon: 'log', view: () => <Log /> },
  library: { name: 'LibraryFiles', icon: 'library', view: () => <LibraryFiles /> },
  about: { name: 'About', icon: 'info', view: () => <About /> },
}

const FEW = 4

// Addresses, those that are easy to type first
const Addresses = ({ ips }: { ips: string[] }) => {
  const { t } = useTranslation()
  const [isWhole, setIsWhole] = useState(false)
  const sorted = [...ips.filter(ip => !ip.includes(':')), ...ips.filter(ip => ip.includes(':'))]
  const more = sorted.length - FEW
  return (
    <>
      {(isWhole || more <= 1 ? sorted : sorted.slice(0, FEW)).map(ip => (
        <span key={ip}>{ip}</span>
      ))}
      {!isWhole && more > 1 && (
        <button type='button' className='server-more' onClick={() => setIsWhole(true)}>
          {t('MoreCount', { number: more })}
        </button>
      )}
    </>
  )
}

const Identity = ({ network }: Pick<Runtime, 'network'>) => {
  const { t } = useTranslation()
  const version = useVersion()
  const { http_port: http, https_port: https, peers_port: peers, local_ips: local, public_ips: open } = network || {}
  return (
    <>
      <div className='server-name'>
        <Mark size={52} />
        <div>
          <h2>{brand.name}</h2>
          <small>{version}</small>
        </div>
      </div>
      {network && (
        <dl className='server-facts'>
          <dt>{t('WebPort')}</dt>
          <dd>{[http && (https ? `${http} (HTTP)` : http), https && `${https} (HTTPS)`].filter(Boolean).join(', ')}</dd>
          <dt>{t('PeersPort')}</dt>
          <dd>{peers || '–'}</dd>
          <dt>{t('LocalIps')}</dt>
          <dd>{local?.length ? <Addresses ips={local} /> : '–'}</dd>
          <dt>{t('PublicIps')}</dt>
          <dd>{open?.length ? <Addresses ips={open} /> : t('NotKnown')}</dd>
        </dl>
      )}
    </>
  )
}

const Now = () => {
  const { t } = useTranslation()
  const runtime = useRuntime()
  const [isAsked, setIsAsked] = useState(false)
  const { bt = {}, network, shutdown_enabled: canTurnOff } = runtime || {}

  return (
    <section className='box server-now' aria-label={brand.name}>
      <Identity network={network} />
      <h3>{t('NowOnServer')}</h3>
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
      </div>
      <div className='duo duo-even'>
        <SpeedTest />
        <Now />
      </div>
    </>
  )
}

import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { urls } from '~/lib/api'
import { formatPeers, formatSize, formatSpeed } from '~/lib/format'
import { Spinner } from '~/ui/parts'
import { address } from '~/ui/router'
import { useRuntime } from './runtime'

// What the server says about itself
export const Status = () => {
  const { t } = useTranslation()
  const runtime = useRuntime()
  const [isRawShown, setIsRawShown] = useState(false)
  if (!runtime) return <Spinner />

  const { bt = {} } = runtime
  const services = [
    { name: 'DLNA', isOn: runtime.dlna_enabled },
    { name: 'Bonjour', isOn: runtime.bonjour_enabled },
    { name: 'WebDAV', isOn: runtime.webdav_enabled },
    { name: 'FUSE', isOn: runtime.fuse_enabled },
  ]
  const numbers = [
    [t('Torrents'), bt.torrent_count || 0],
    [t('ActiveStreams'), bt.active_streams || 0],
    [t('Loaded'), `${formatSize(bt.loaded_size)} / ${formatSize(bt.total_size)}`],
    [t('PeersOnly'), `${bt.active_peers || 0} / ${bt.total_peers || 0}`],
    [t('Seeders'), bt.connected_seeders || 0],
    [`↓ ${t('Speed')}`, formatSpeed(bt.download_speed)],
    [`↑ ${t('Speed')}`, formatSpeed(bt.upload_speed)],
    [t('ListenPort'), bt.listen_port || t('Auto')],
  ]

  return (
    <>
      <section className='box'>
        <div className='row'>
          {runtime.friendly_name && <b>{runtime.friendly_name}</b>}
          {services.map(({ name, isOn }) => (
            <span key={name} className={`service ${isOn ? 'service-on' : ''}`}>
              {name}
              <span className='hidden-text'> {t(isOn ? 'SwitchedOn' : 'SwitchedOff')}</span>
            </span>
          ))}
        </div>
        <div className='numbers'>
          {numbers.map(([name, value]) => (
            <div key={name}>
              <b>{value}</b>
              {name}
            </div>
          ))}
        </div>
      </section>

      {Boolean(bt.torrents?.length) && (
        <section className='box status-torrents'>
          <table>
            <thead>
              <tr>
                <th>{t('Title')}</th>
                <th>{t('Status')}</th>
                <th>{t('Loaded')}</th>
                <th>{t('Peers')}</th>
                <th>↓ / ↑</th>
              </tr>
            </thead>
            <tbody>
              {bt.torrents!.map(torrent => (
                <tr key={torrent.hash}>
                  <td>
                    <a href={address('torrent', torrent.hash)}>{torrent.title || torrent.name || torrent.hash}</a>
                  </td>
                  <td>{torrent.stat_string}</td>
                  <td>
                    {formatSize(torrent.loaded_size)} / {formatSize(torrent.torrent_size)}
                  </td>
                  <td>{formatPeers(torrent) || 0}</td>
                  <td>
                    {formatSpeed(torrent.download_speed)} / {formatSpeed(torrent.upload_speed)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </section>
      )}

      <div className='row'>
        <button type='button' className='button' onClick={() => setIsRawShown(!isRawShown)}>
          {t(isRawShown ? 'HideRawStat' : 'ShowRawStat')}
        </button>
        <a className='button' href={urls.apiDocs()} target='_blank' rel='noreferrer'>
          {t('ApiDocs')}
        </a>
      </div>
      {isRawShown && (
        <pre className='raw' tabIndex={0}>
          {bt.raw_stat}
        </pre>
      )}
    </>
  )
}

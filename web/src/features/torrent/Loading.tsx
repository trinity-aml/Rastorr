import { useEffect, useEffectEvent, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { useBitRate } from '~/lib/bitRate'
import { bufferAhead, isWaiting } from '~/lib/bufferAhead'
import { formatBits, formatPeers, formatSize, formatSpeed, shortTime } from '~/lib/format'
import { speedHistory, type Sample } from '~/lib/speedHistory'
import { useStored } from '~/lib/stored'
import { useCache } from '~/lib/swarm'
import { useSettings } from '~/lib/torrents'
import type { CacheState, Torrent, TorrentFile } from '~/lib/types'
import { STATES } from '~/features/library/Card'
import { Dialog } from '~/ui/Dialog'
import { Icon } from '~/ui/Icon'
import { Toggle } from '~/ui/parts'
import { CacheMap, Letters } from './CacheMap'
import { useHasMediaInfo } from './MediaInfo'
import { SpeedChart } from './SpeedChart'

const LATELY = 10_000
const POLL = 500
const NOTHING: CacheState = {}
// So many more times waiting than not make a film that stops. A jump is over sooner.
const OFTEN = 6

// Whether the download keeps up with the film: 'Enough', 'NotEnough', or '' if that is not known. A low speed alone
// is no harm as long as the film has not come to a piece that is missing.
export const verdictOf = (
  history: Sample[],
  bitRate: number,
  ahead: { loaded: number; wanted: number } | null,
  isLate: boolean,
): 'Enough' | 'NotEnough' | '' => {
  if (!bitRate || !history.length) return ''
  // with a full cache there is nothing to load
  if (ahead && ahead.loaded >= ahead.wanted * 0.8) return 'Enough'
  const last = history[history.length - 1].time
  const lately = history.filter(({ time }) => time > last - LATELY)
  const speed = (lately.reduce((sum, { down }) => sum + down, 0) / lately.length) * 8
  if (speed >= bitRate) return 'Enough'
  return isLate ? 'NotEnough' : ''
}

// Whether something has been true most of the time lately
const useOften = (isTrue: boolean) => {
  const [times, setTimes] = useState(0)
  const count = useEffectEvent(() => setTimes(now => Math.max(Math.min(now + (isTrue ? 1 : -1), OFTEN + 2), 0)))
  useEffect(() => {
    const timer = window.setInterval(() => count(), POLL)
    return () => window.clearInterval(timer)
  }, [])
  return times >= OFTEN
}

const Numbers = ({ torrent, children }: { torrent: Torrent; children?: ReactNode }) => {
  const { t } = useTranslation()
  return (
    <div className='numbers'>
      <div>
        <b>{formatSpeed(torrent.download_speed)}</b>
        {t('DownloadSpeed')}
      </div>
      <div>
        <b>{formatSpeed(torrent.upload_speed)}</b>
        {t('UploadSpeed')}
      </div>
      <div>
        <b>{formatPeers(torrent) || '0 / 0 · 0'}</b>
        {t('Peers')}
      </div>
      {children}
      <div>
        <b>{t(STATES[torrent.stat] || 'TorrentInDb')}</b>
        {t('TorrentStatus')}
      </div>
    </div>
  )
}

export const Loading = ({ torrent, files }: { torrent: Torrent; files: TorrentFile[] }) => {
  const { t } = useTranslation()
  const { hash } = torrent
  const [isWhole, setIsWhole] = useStored('isWholeCacheShown', false)
  const [hasPriorities, setHasPriorities] = useStored('isSnakeDebugMode', false)
  const [isOpen, setIsOpen] = useState(false)
  const cache = useCache(hash, POLL) || NOTHING
  const settings = useSettings()
  const hasMediaInfo = useHasMediaInfo()
  const history = speedHistory(hash)
  // which of several files is watched is not known here
  const isOneFilm = files.length === 1 && history.length > 0
  const bitRate = useBitRate(hash, hasMediaInfo && isOneFilm ? files[0].id : undefined, !!cache.Readers?.length)
  const ahead = bufferAhead(cache, bitRate)
  const verdict = verdictOf(history, bitRate, ahead, useOften(isWaiting(cache)))
  // a torrent that nobody watches has no cache
  const hasPieces = (cache.PiecesCount || 0) > 0
  const size = settings?.CacheSize || cache.Capacity || 0

  return (
    <div className={`duo ${isWhole ? '' : 'duo-even'}`}>
      <section className='box'>
        <h2>{t(verdict ? `Speed${verdict}` : 'SpeedChart')}</h2>
        {bitRate > 0 && (
          <p className='soft'>
            {t('BitRate')}: {formatBits(bitRate)}
          </p>
        )}
        <SpeedChart history={history} bitRate={bitRate} />
        <Numbers torrent={torrent} />
      </section>

      <section className='box'>
        <div className='box-head'>
          <h2>
            {ahead
              ? `${t('BufferAhead')}: ${ahead.seconds === null ? formatSize(ahead.loaded) : shortTime(ahead.seconds)}`
              : t('Cache')}
          </h2>
          <button type='button' className='button button-small' disabled={!hasPieces} onClick={() => setIsOpen(true)}>
            <Icon name='fullscreen' />
            {t('CacheInWindow')}
          </button>
        </div>
        <p className='soft'>
          {t('CacheFilled', { filled: formatSize(cache.Filled), size: formatSize(size) })}
          {hasPieces &&
            ` · ${t('PiecesCount')}: ${cache.PiecesCount} · ${t('PiecesLength')}: ${formatSize(cache.PiecesLength)}`}
        </p>
        <div
          className='meter'
          role='progressbar'
          aria-label={t('Cache')}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={size ? Math.min(Math.round(((cache.Filled || 0) / size) * 100), 100) : 0}
        >
          <i style={{ width: `${size ? Math.min(((cache.Filled || 0) / size) * 100, 100) : 0}%` }} />
        </div>
        {hasPieces ? (
          <CacheMap key={String(isWhole)} cache={cache} isWhole={isWhole} hasPriorities={hasPriorities} />
        ) : (
          <p className='map-empty soft'>{t('CacheEmpty')}</p>
        )}
        {hasPieces && hasPriorities && <Letters />}
        <div className='toggles'>
          <Toggle label={t('AllPieces')} isOn={isWhole} onChange={setIsWhole} />
          <Toggle label={t('DebugMode')} isOn={hasPriorities} onChange={setHasPriorities} />
        </div>
      </section>

      {isOpen && (
        <Dialog title={t('DetailedCacheView.header')} onClose={() => setIsOpen(false)} width='most'>
          <Numbers torrent={torrent}>
            <div>
              <b>{formatSize(torrent.torrent_size)}</b>
              {t('Size')}
            </div>
            <div>
              <b>{cache.PiecesCount || 0}</b>
              {t('PiecesCount')}
            </div>
            <div>
              <b>{formatSize(cache.PiecesLength)}</b>
              {t('PiecesLength')}
            </div>
          </Numbers>
          <Toggle label={t('DebugMode')} isOn={hasPriorities} onChange={setHasPriorities} />
          {hasPriorities && <Letters />}
          <CacheMap cache={cache} isWhole hasPriorities={hasPriorities} />
        </Dialog>
      )}
    </div>
  )
}

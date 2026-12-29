import { useTranslation } from 'react-i18next'

import { useBitRate } from '~/lib/bitRate'
import { bufferAhead } from '~/lib/bufferAhead'
import { formatBits, formatPeers, formatSize, formatSpeed, shortTime } from '~/lib/format'
import { speedHistory, type Sample } from '~/lib/speedHistory'
import { useStored } from '~/lib/stored'
import { useCache } from '~/lib/swarm'
import { useSettings } from '~/lib/torrents'
import type { Torrent, TorrentFile } from '~/lib/types'
import { STATES } from '~/features/library/Card'
import { Toggle } from '~/ui/parts'
import { CacheMap } from './CacheMap'
import { useHasMediaInfo } from './MediaInfo'
import { SpeedChart } from './SpeedChart'

const LATELY = 10_000

// Whether the download keeps up with the film: 'Enough', 'NotEnough', or '' if that is not known
export const verdictOf = (
  history: Sample[],
  bitRate: number,
  ahead: { loaded: number; wanted: number } | null,
): 'Enough' | 'NotEnough' | '' => {
  if (!bitRate || !history.length) return ''
  // with a full cache there is nothing to load
  if (ahead && ahead.loaded >= ahead.wanted * 0.8) return 'Enough'
  const last = history[history.length - 1].time
  const lately = history.filter(({ time }) => time > last - LATELY)
  const speed = (lately.reduce((sum, { down }) => sum + down, 0) / lately.length) * 8
  return speed >= bitRate ? 'Enough' : 'NotEnough'
}

export const Loading = ({ torrent, files }: { torrent: Torrent; files: TorrentFile[] }) => {
  const { t } = useTranslation()
  const { hash, stat } = torrent
  const [isWhole, setIsWhole] = useStored('isWholeCacheShown', false)
  const [hasPriorities, setHasPriorities] = useStored('isSnakeDebugMode', false)
  const cache = useCache(hash, 500) || {}
  const settings = useSettings()
  const hasMediaInfo = useHasMediaInfo()
  const history = speedHistory(hash)
  // which of several files is watched is not known here
  const isOneFilm = files.length === 1 && history.length > 0
  const bitRate = useBitRate(hash, hasMediaInfo && isOneFilm ? files[0].id : undefined)
  const ahead = bufferAhead(cache, bitRate)
  const verdict = verdictOf(history, bitRate, ahead)
  const size = settings?.CacheSize || cache.Capacity || 0

  return (
    <div className='duo'>
      <section className='box'>
        <h2>{t(verdict ? `Speed${verdict}` : 'SpeedChart')}</h2>
        {bitRate > 0 && (
          <p className='soft'>
            {t('BitRate')}: {formatBits(bitRate)}
          </p>
        )}
        <SpeedChart history={history} bitRate={bitRate} />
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
          <div>
            <b>{t(STATES[stat] || 'TorrentInDb')}</b>
            {t('TorrentStatus')}
          </div>
        </div>
      </section>

      <section className='box'>
        <h2>
          {ahead
            ? `${t('BufferAhead')}: ${ahead.seconds === null ? formatSize(ahead.loaded) : shortTime(ahead.seconds)}`
            : t('Cache')}
        </h2>
        <p className='soft'>{t('CacheFilled', { filled: formatSize(cache.Filled), size: formatSize(size) })}</p>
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
        <CacheMap cache={cache} isWhole={isWhole} hasPriorities={hasPriorities} />
        {(cache.PiecesCount || 0) > 0 && (
          <p className='soft map-legend'>
            {t('PiecesCount')}: {cache.PiecesCount} · {t('PiecesLength')}: {formatSize(cache.PiecesLength)}
          </p>
        )}
        <Toggle label={t('AllPieces')} isOn={isWhole} onChange={setIsWhole} />
        <Toggle label={t('DebugMode')} isOn={hasPriorities} onChange={setHasPriorities} />
      </section>
    </div>
  )
}

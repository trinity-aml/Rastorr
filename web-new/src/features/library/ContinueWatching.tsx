import { useTranslation } from 'react-i18next'

import type { Unfinished } from '~/lib/continueWatching'
import { shortTime } from '~/lib/format'
import { describeTitle, episodeCode } from '~/lib/titles'
import { setViewed } from '~/lib/viewed'
import { play } from '~/features/play/play'
import { Icon } from '~/ui/Icon'
import { Poster } from './Poster'

const MOST = 10

export const ContinueWatching = ({ unfinished }: { unfinished: Unfinished[] }) => {
  const { t } = useTranslation()
  if (!unfinished.length) return null

  return (
    <section aria-label={t('ContinueWatching')}>
      <h2 className='library-head'>{t('ContinueWatching')}</h2>
      <div className='going'>
        {unfinished.slice(0, MOST).map(({ torrent, file, position, duration }) => {
          const title = describeTitle(torrent).text || torrent.hash
          const place =
            duration > position ? t('TimeLeft', { time: shortTime(duration - position) }) : shortTime(position)
          return (
            <div key={torrent.hash} className='going-item'>
              <button
                type='button'
                className='going-play'
                aria-label={`${title}: ${t('ContinueFrom', { time: shortTime(position) })}`}
                onClick={() => play({ torrent, file, isResumed: true })}
              >
                <Poster src={torrent.poster} title='' />
                <span className='going-text'>
                  <b>{title}</b>
                  <span>{[episodeCode(file.path), place].filter(Boolean).join(' · ')}</span>
                </span>
                <span className='going-icon'>
                  <Icon name='play' />
                </span>
                {duration > 0 && <i style={{ width: `${Math.min((position / duration) * 100, 100)}%` }} />}
              </button>
              <button
                type='button'
                className='going-remove'
                title={t('RemoveFromList')}
                aria-label={`${title}: ${t('RemoveFromList')}`}
                // it stays marked as viewed
                onClick={() => void setViewed(torrent.hash, file.id)}
              >
                <Icon name='close' />
              </button>
            </div>
          )
        })}
      </div>
    </section>
  )
}

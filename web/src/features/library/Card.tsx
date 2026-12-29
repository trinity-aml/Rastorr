import { memo } from 'react'
import { useTranslation } from 'react-i18next'

import type { Unfinished } from '~/lib/continueWatching'
import { canPlayHere, filesOf, playableFiles } from '~/lib/files'
import { formatPeers, formatSize, formatSpeed, shortTime } from '~/lib/format'
import type { GstRuntime } from '~/lib/gstreamer'
import { fileLink, openAddress, playlistLink, vlcLink } from '~/lib/players'
import { useStored } from '~/lib/stored'
import { describeTitle } from '~/lib/titles'
import { changeTorrents } from '~/lib/torrents'
import { GETTING_INFO, IN_DB, PRELOAD, WORKING, CLOSED, type Torrent } from '~/lib/types'
import { play } from '~/features/play/play'
import { Icon } from '~/ui/Icon'
import { Menu } from '~/ui/Menu'
import { address } from '~/ui/router'
import { adding, deleting } from './actions'
import { Poster } from './Poster'

export const STATES: Record<number, string> = {
  [GETTING_INFO]: 'TorrentGettingInfo',
  [PRELOAD]: 'TorrentPreload',
  [WORKING]: 'TorrentWorking',
  [CLOSED]: 'TorrentClosed',
  [IN_DB]: 'TorrentInDb',
}

// Whether the button Play can do something; it is not known as long as the files are not
export const canPlay = (torrent: Torrent, action: string, runtime: GstRuntime) => {
  if (!filesOf(torrent).length) return true
  return playableFiles(torrent).some(file => action || canPlayHere(file, runtime))
}

interface Props {
  torrent: Torrent
  // what was not watched to the end
  resume?: Unfinished
  action: string
  runtime: GstRuntime
  mediaBase: string | null
  // with it the card can only be selected
  onSelect?: (hash: string) => void
  isSelected?: boolean
}

export const Card = memo(({ torrent, resume, action, runtime, mediaBase, onSelect, isSelected }: Props) => {
  const { t } = useTranslation()
  const [isVlcUsed] = useStored('isVlcUsed', false)
  const [isVlcShown] = useStored('showQuickVlcButton', false)
  const { hash, poster, stat, download_speed: speed = 0 } = torrent
  const { text, year, resolution } = describeTitle(torrent)
  const title = text || hash
  const files = playableFiles(torrent)
  const details = [year, resolution, torrent.torrent_size && formatSize(torrent.torrent_size)].filter(Boolean)
  const peers = formatPeers(torrent)
  const isActive = [GETTING_INFO, PRELOAD, WORKING].includes(stat)
  const resumeTime = resume && shortTime(resume.position)

  const cover = (
    <>
      <Poster src={poster} title={title} />
      {isActive && (
        <span className={`card-state card-state-${stat}`} title={t(STATES[stat])}>
          {speed > 0 && stat !== GETTING_INFO ? formatSpeed(speed) : t(STATES[stat])}
        </span>
      )}
    </>
  )

  return (
    <article className='card'>
      <div className='card-cover'>
        {onSelect ? (
          <button
            type='button'
            className='card-link'
            role='checkbox'
            aria-checked={Boolean(isSelected)}
            aria-label={title}
            onClick={() => onSelect(hash)}
          >
            {cover}
            <span className={`card-tick ${isSelected ? 'card-tick-on' : ''}`}>
              {isSelected && <Icon name='check' />}
            </span>
          </button>
        ) : (
          <>
            <a className='card-link' href={address('torrent', hash)} aria-label={title}>
              {cover}
            </a>
            <div className='card-buttons'>
              {resume ? (
                <button
                  type='button'
                  className='card-play card-resume'
                  title={t('ContinueFrom', { time: resumeTime })}
                  aria-label={`${title}: ${t('ContinueFrom', { time: resumeTime })}`}
                  onClick={() => play({ torrent, file: resume.file, isResumed: true })}
                >
                  <Icon name='play' />
                  {resumeTime}
                </button>
              ) : (
                canPlay(torrent, action, runtime) && (
                  <button
                    type='button'
                    className='card-play'
                    title={t('Play')}
                    aria-label={`${title}: ${t('Play')}`}
                    onClick={() => play({ torrent })}
                  >
                    <Icon name='play' />
                  </button>
                )
              )}
            </div>
            <Menu
              label={`${title}: ${t('Actions')}`}
              className='card-more'
              items={[
                resume &&
                  canPlay(torrent, action, runtime) && {
                    label: t(files.length > 1 ? 'ChooseFile' : 'Play'),
                    icon: 'play',
                    onClick: () => play({ torrent }),
                  },
                isVlcUsed &&
                  isVlcShown &&
                  files.length === 1 && {
                    label: t('OpenIn', { name: 'VLC' }),
                    icon: 'open',
                    onClick: () => openAddress(vlcLink(fileLink(hash, files[0]), mediaBase)),
                  },
                { label: t('DownloadPlaylist'), icon: 'playlist', href: playlistLink(hash, title) },
                { label: t('Edit'), icon: 'edit', onClick: () => adding.set({ torrent }) },
                { label: t('Drop'), icon: 'drop', onClick: () => void changeTorrents('drop', [hash]) },
                { label: t('Delete'), icon: 'trash', isBad: true, onClick: () => deleting.set([hash]) },
              ]}
            >
              <Icon name='more' />
            </Menu>
          </>
        )}
      </div>
      <h3 className='card-title' title={torrent.title || torrent.name}>
        {title}
      </h3>
      <p className='card-details'>{details.join(' · ') || (isActive ? '' : t(STATES[stat] || 'TorrentInDb'))}</p>
      {peers && (
        <p className='card-details' title={t('Peers')}>
          {peers}
        </p>
      )}
    </article>
  )
})

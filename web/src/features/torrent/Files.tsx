import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { urls } from '~/lib/api'
import { canPlayHere } from '~/lib/files'
import { formatSize, shortTime } from '~/lib/format'
import { useGstRuntime } from '~/lib/gstreamer'
import { externalLink, useMediaBase } from '~/lib/mediaBase'
import { chosenPlayers, fileLink, filesPlayers, playlistLink, usePlayAction } from '~/lib/players'
import { isStandalone } from '~/lib/platform'
import { baseName, parseTitle } from '~/lib/titles'
import type { Torrent, TorrentFile, ViewedFile } from '~/lib/types'
import { removeViewed, setViewed } from '~/lib/viewed'
import { play } from '~/features/play/play'
import { Icon } from '~/ui/Icon'
import { Menu } from '~/ui/Menu'
import { Find, Round, Toggle } from '~/ui/parts'
import { copyAndTell, toast } from '~/ui/toast'
import { MediaInfo, useHasMediaInfo } from './MediaInfo'

// With fewer files there is nothing to search
const FEW_FILES = 5
// Files without a season, if there are others with one
const NO_SEASON = 0

interface Props {
  torrent: Torrent
  // those that can be played
  files: TorrentFile[]
  viewed: ViewedFile[]
}

export const Files = ({ torrent, files, viewed }: Props) => {
  const { t } = useTranslation()
  const { hash } = torrent
  const [text, setText] = useState('')
  const [isOnlyNew, setIsOnlyNew] = useState(false)
  const [season, setSeason] = useState<number>()
  const [described, setDescribed] = useState<TorrentFile>()
  const hasMediaInfo = useHasMediaInfo()
  const runtime = useGstRuntime()
  const mediaBase = useMediaBase()
  const action = usePlayAction()
  const players = chosenPlayers()

  const rows = useMemo(() => {
    const marks = new Map(viewed.map(mark => [mark.file_index, mark]))
    return files.map((file, index) => {
      // the folder may say the season
      const { season: number, episode, resolution } = parseTitle(file.path)
      const title = parseTitle(baseName(file.path)).title || baseName(file.path)
      return { file, index, title, season: number || NO_SEASON, episode, resolution, mark: marks.get(file.id) }
    })
  }, [files, viewed])
  const hasEpisodes = rows.some(({ episode }) => episode)
  const seasons = [...new Set(rows.flatMap(row => (row.season ? [row.season] : [])))].sort((a, b) => a - b)
  const groups = rows.some(row => !row.season) ? [...seasons, NO_SEASON] : seasons
  // the season that is watched now, or the first in the list
  const lastSeason = rows.filter(({ mark, season: number }) => mark && number).pop()?.season
  const openSeason = season ?? lastSeason ?? rows.find(row => row.season)?.season

  const wanted = text.trim().toLowerCase()
  const shown = rows.filter(
    row =>
      // a name is searched for in all seasons
      (wanted ? row.file.path.toLowerCase().includes(wanted) : seasons.length < 2 || row.season === openSeason) &&
      !(isOnlyNew && row.mark),
  )
  const name = torrent.name || torrent.title

  const preload = (file: TorrentFile) => {
    // the answer comes when it is done
    void fetch(`${urls.stream()}?link=${hash}&index=${file.id}&preload`).catch(() => toast(t('ActionFailed')))
    toast(t('PreloadStarted'))
  }

  return (
    <section aria-label={t('Playlist')}>
      {files.length > FEW_FILES && (
        <div className='row files-filter'>
          <Find className='grow' label={t('FilterFiles')} value={text} onChange={setText} />
          <Toggle label={t('NotViewedYet')} isOn={isOnlyNew} onChange={setIsOnlyNew} />
        </div>
      )}
      {seasons.length > 1 && !wanted && (
        <div className='chips' role='group' aria-label={t('SelectSeason')}>
          {groups.map(number => (
            <button
              key={number}
              type='button'
              className='chip'
              aria-pressed={number === openSeason}
              onClick={() => setSeason(number)}
            >
              {number === NO_SEASON ? t('Other') : `${t('Season')} ${number}`}
            </button>
          ))}
        </div>
      )}

      {!shown.length && <p className='soft'>{t('NothingFound')}</p>}
      <ul className='files'>
        {shown.map(({ file, index, title, season: number, episode, resolution, mark }) => {
          const link = fileLink(hash, file)
          // several files without numbers are told apart by their full names
          const text = files.length > 1 && (!hasEpisodes || !episode) ? baseName(file.path) : title
          const canPlay = Boolean(action) || canPlayHere(file, runtime)
          const position = mark?.timecode || 0
          const details = [
            seasons.length === 1 && number ? `${t('Season')} ${number}` : '',
            resolution,
            formatSize(file.length),
            position > 0 && shortTime(position),
          ].filter(Boolean)
          const isLast = index === files.length - 1
          const label = episode || (files.length > 1 ? index + 1 : <Icon name='play' />)
          return (
            <li key={file.id} className={`file ${mark ? 'file-viewed' : ''}`}>
              {canPlay ? (
                <button
                  type='button'
                  className='file-play'
                  title={t('Play')}
                  aria-label={`${text}${episode ? ` ${episode}` : ''}: ${t('Play')}`}
                  onClick={() => play({ torrent, file })}
                >
                  <span className='file-number'>{label}</span>
                  <span className='file-icon'>
                    <Icon name='play' />
                  </span>
                </button>
              ) : (
                <span className='file-play file-play-not' title={t('PlaybackFailed')}>
                  {episode || index + 1}
                </span>
              )}
              <span className='file-text' title={file.path}>
                <span className='file-name'>{text}</span>
                <small>{details.join(' · ')}</small>
              </span>
              <span className='file-buttons'>
                {hasMediaInfo && (
                  <Round icon='info' label={`${text}: ${t('Info')}`} onClick={() => setDescribed(file)} />
                )}
                <Round
                  icon='copy'
                  label={`${text}: ${t('CopyLink')}`}
                  onClick={() => void copyAndTell(externalLink(link, mediaBase).toString())}
                />
              </span>
              <Menu
                label={`${text}: ${t('Actions')}`}
                items={() => [
                  ...players.map(player => ({
                    label: t('OpenIn', { name: player.name }),
                    icon: 'open' as const,
                    href: player.file(link, mediaBase),
                  })),
                  { label: t('Preload'), icon: 'bolt', onClick: () => preload(file) },
                  // an installed page has no tab to show it in
                  (!isStandalone() || !players.length) && {
                    label: t('OpenLink'),
                    icon: 'open',
                    href: link,
                    isNewTab: true,
                  },
                  {
                    label: t('CopyLink'),
                    icon: 'copy',
                    onClick: () => void copyAndTell(externalLink(link, mediaBase).toString()),
                  },
                  // there is nothing to go on with after the last one
                  ...(isLast
                    ? []
                    : filesPlayers(hash, name, files.slice(index), mediaBase).map(({ name: player, href }) => ({
                        label: t('PlayFromHereIn', { name: player }),
                        icon: 'playlist' as const,
                        href,
                      }))),
                  !isLast && {
                    label: t('PlaylistFromHere'),
                    icon: 'download',
                    href: playlistLink(hash, name, file.id),
                  },
                  hasMediaInfo && { label: t('Info'), icon: 'info', onClick: () => setDescribed(file) },
                ]}
              />
              <button
                type='button'
                className='round file-mark'
                aria-pressed={Boolean(mark)}
                title={t(mark ? 'MarkNotViewed' : 'MarkViewed')}
                aria-label={`${text}: ${t(mark ? 'MarkNotViewed' : 'MarkViewed')}`}
                onClick={() => void (mark ? removeViewed(hash, file.id) : setViewed(hash, file.id))}
              >
                <Icon name='check' />
              </button>
            </li>
          )
        })}
      </ul>

      {described && (
        <MediaInfo
          hash={hash}
          file={described.id}
          title={baseName(described.path)}
          onClose={() => setDescribed(undefined)}
        />
      )}
    </section>
  )
}

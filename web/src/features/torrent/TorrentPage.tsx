import { useEffect, useMemo } from 'react'
import { useTranslation } from 'react-i18next'

import { categoryName } from '~/lib/categories'
import { useContinueWatching } from '~/lib/continueWatching'
import { canPlayHere, filesOf, isPlayable } from '~/lib/files'
import { formatSize, shortTime } from '~/lib/format'
import { useGstRuntime } from '~/lib/gstreamer'
import { externalLink, useMediaBase } from '~/lib/mediaBase'
import { magnetLink } from '~/lib/library'
import { chosenPlayers, fileLink, filesPlayers, playlistLink, usePlayAction } from '~/lib/players'
import { baseName, describeTitle, episodeCode, parseTitle } from '~/lib/titles'
import { changeTorrents, getTorrent, useTorrents } from '~/lib/torrents'
import { CLOSED, IN_DB, type Torrent } from '~/lib/types'
import { removeAllViewed, useViewed } from '~/lib/viewed'
import { adding, deleting } from '~/features/library/actions'
import { STATES } from '~/features/library/Card'
import { Poster } from '~/features/library/Poster'
import { play } from '~/features/play/play'
import { Icon } from '~/ui/Icon'
import { Menu } from '~/ui/Menu'
import { Spinner, Tabs } from '~/ui/parts'
import { address, replace } from '~/ui/router'
import { copyAndTell } from '~/ui/toast'
import { AllFiles } from './AllFiles'
import { Files } from './Files'
import { Backdrop, FilmHead, FilmMore, useFilm } from './Film'
import { Loading } from './Loading'
import './torrent.css'

const TABS = ['files', 'cache', 'all'] as const
type Tab = (typeof TABS)[number]

// The names of the files may have to come from other people first. Asking wakes the torrent, and keeps it awake.
const useWakeForFiles = (hash: string, isWanted: boolean) => {
  useEffect(() => {
    if (!isWanted) return undefined
    const wake = () => void getTorrent(hash).catch(() => {})
    wake()
    const timer = window.setInterval(wake, 5000)
    return () => window.clearInterval(timer)
  }, [hash, isWanted])
}

const Page = ({ torrent, tab }: { torrent: Torrent; tab: Tab }) => {
  const { t } = useTranslation()
  const { hash, title, name, poster, category, stat } = torrent
  const runtime = useGstRuntime()
  const mediaBase = useMediaBase()
  const action = usePlayAction()
  const allViewed = useViewed()
  const viewed = useMemo(() => allViewed.filter(file => file.hash === hash), [allViewed, hash])
  const list = useMemo(() => [torrent], [torrent])
  const [resume] = useContinueWatching(list)
  const files = filesOf(torrent)
  const playable = useMemo(() => files.filter(isPlayable), [files])
  useWakeForFiles(hash, !files.length)
  const film = useFilm(torrent)
  const cover = poster || film?.poster

  const { text, year, resolution } = describeTitle(torrent)
  // the name of the release says more than the title
  const original = name && name !== text ? name : title !== text ? title : ''
  const usable = playable.filter(file => action || canPlayHere(file, runtime))
  const isPlayShown = usable.length > 0 || !files.length
  // the playlist of the server begins there as well
  const latest = playable.filter(({ id }) => viewed.some(({ file_index: file }) => file === id)).pop()
  const latestCode = latest && playable.length > 1 ? episodeCode(latest.path) || baseName(latest.path) : ''
  const playlist = playlistLink(hash, name || title)
  // other programs open the film, or all episodes from the latest on
  const others =
    playable.length === 1
      ? chosenPlayers().map(({ name: player, file }) => ({
          name: player,
          href: file(fileLink(hash, playable[0]), mediaBase),
        }))
      : playable.length
        ? filesPlayers(hash, name || title, latest ? playable.slice(playable.indexOf(latest)) : playable, mediaBase)
        : []

  const about = [
    // the film says it better
    !film?.years && year,
    resolution,
    torrent.torrent_size && formatSize(torrent.torrent_size),
    category && categoryName(category, t),
    playable.length > 1 && t('FilesCount', { number: playable.length }),
    ![IN_DB, CLOSED].includes(stat) && t(STATES[stat]),
  ].filter(Boolean)

  return (
    <>
      <header className={`hero ${film ? 'hero-film' : ''}`}>
        {cover && <img className='hero-back' src={cover} alt='' />}
        {film?.backdrop && <Backdrop key={film.backdrop} src={film.backdrop} />}
        <a className='round hero-return' href={address()} aria-label={t('BackToLibrary')} title={t('BackToLibrary')}>
          <Icon name='back' />
        </a>
        <div className='hero-in'>
          <div className='hero-poster'>
            <Poster src={cover} title={text || hash} />
          </div>
          <div className='hero-text'>
            {/* of the names in several languages one is enough */}
            <h1>{(film && text.includes(' / ') && film.title) || text || hash}</h1>
            {original && <p className='hero-name'>{original}</p>}
            <p>{about.join(' · ')}</p>
            {latestCode && (
              <p>
                {t('LatestFilePlayed')} {latestCode}
              </p>
            )}
          </div>
          {film && <FilmHead key={film.id} film={film} />}
          <div className='row hero-buttons'>
            {isPlayShown &&
              (resume ? (
                <button
                  type='button'
                  className='button button-main'
                  onClick={() => play({ torrent, file: resume.file, isResumed: true })}
                >
                  <Icon name='play' />
                  {[episodeCode(resume.file.path), t('ContinueFrom', { time: shortTime(resume.position) })]
                    .filter(Boolean)
                    .join(' · ')}
                </button>
              ) : (
                <button type='button' className='button button-main' onClick={() => play({ torrent })}>
                  <Icon name='play' />
                  {t('Play')}
                </button>
              ))}
            {others.map(({ name: player, href }) => (
              <a key={player} className='button' href={href}>
                {player}
              </a>
            ))}
            <Menu
              label={t('Playlist')}
              className='button'
              items={[
                { label: t('DownloadPlaylist'), icon: 'download', href: playlist },
                latest &&
                  playable.length > 1 && {
                    label: `${t('DownloadPlaylist')}: ${t('FromLatestFile').toLowerCase()}`,
                    icon: 'download',
                    href: `${playlist}&fromlast`,
                  },
                {
                  label: t('CopyLink'),
                  icon: 'copy',
                  onClick: () => void copyAndTell(externalLink(playlist, mediaBase).toString()),
                },
              ]}
            >
              <Icon name='playlist' />
              {t('Playlist')}
            </Menu>
            <Menu
              label={t('Actions')}
              items={[
                resume &&
                  usable.length > 1 && {
                    label: t('ChooseFile'),
                    icon: 'play',
                    onClick: () => play({ torrent }),
                  },
                { label: t('Edit'), icon: 'edit', onClick: () => adding.set({ torrent }) },
                {
                  label: t('CopyHash'),
                  icon: 'magnet',
                  onClick: () => void copyAndTell(magnetLink({ hash, title: name || title })),
                },
                viewed.length > 0 && {
                  label: t('RemoveViews'),
                  icon: 'eyeOff',
                  onClick: () => void removeAllViewed(hash),
                },
                { label: t('DropTorrent'), icon: 'drop', onClick: () => void changeTorrents('drop', [hash]) },
                { label: t('Delete'), icon: 'trash', isBad: true, onClick: () => deleting.set([hash]) },
              ]}
            />
          </div>
        </div>
      </header>

      <Tabs
        label={t('TorrentDetails')}
        open={tab}
        onOpen={id => replace('torrent', hash, id === 'files' ? undefined : id)}
        tabs={[
          { id: 'files', name: parseTitle(name).season || playable.length > 1 ? t('Episodes') : t('Files') },
          { id: 'cache', name: t('DownloadAndCache') },
          { id: 'all', name: t('AllFiles') },
        ]}
      />
      {tab === 'cache' ? (
        <Loading torrent={torrent} files={playable} />
      ) : !files.length ? (
        <div className='empty'>
          <Spinner />
          <p>{t('LookingForFiles')}</p>
        </div>
      ) : tab === 'all' ? (
        <AllFiles hash={hash} files={files} />
      ) : playable.length ? (
        <Files torrent={torrent} files={playable} viewed={viewed} />
      ) : (
        <p className='soft'>{t('NoPlayableFiles')}</p>
      )}
      {tab === 'files' && film && <FilmMore film={film} />}
    </>
  )
}

export const TorrentPage = ({ hash, tab }: { hash: string; tab?: string }) => {
  const { t } = useTranslation()
  const { torrents, isOffline } = useTorrents()
  const torrent = torrents?.find(known => known.hash === hash)

  if (!torrent) {
    return (
      <div className='empty'>
        {torrents || isOffline ? (
          <>
            <h2>{t(torrents ? 'TorrentGone' : 'NoServer')}</h2>
            <a className='button' href={address()}>
              {t('BackToLibrary')}
            </a>
          </>
        ) : (
          <Spinner />
        )}
      </div>
    )
  }
  return <Page key={hash} torrent={torrent} tab={TABS.find(known => known === tab) || 'files'} />
}

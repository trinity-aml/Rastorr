import { useCallback, useMemo } from 'react'
import { useTranslation } from 'react-i18next'

import { ALL, categoryName, countCategories } from '~/lib/categories'
import { useContinueWatching } from '~/lib/continueWatching'
import { useGstRuntime } from '~/lib/gstreamer'
import { externalLink, useMediaBase } from '~/lib/mediaBase'
import { playlistPlayers, usePlayAction } from '~/lib/players'
import { useStored } from '~/lib/stored'
import { changeTorrents, useTorrents } from '~/lib/torrents'
import type { Torrent } from '~/lib/types'
import { Icon } from '~/ui/Icon'
import { Menu } from '~/ui/Menu'
import { Find, Round, Spinner } from '~/ui/parts'
import { go } from '~/ui/router'
import { copyAndTell } from '~/ui/toast'
import { adding, deleting } from './actions'
import { Card } from './Card'
import { ContinueWatching } from './ContinueWatching'
import { query, selection, shownPlaylist, shownTorrents } from './filters'
import './library.css'

const Playlist = ({ category, text, mediaBase }: { category: string; text: string; mediaBase: string | null }) => {
  const { t } = useTranslation()
  const link = shownPlaylist(category, text)
  return (
    <Menu
      label={t('LibraryPlaylist')}
      items={[
        ...playlistPlayers(link, mediaBase).map(({ name, href }) => ({
          label: t('OpenIn', { name }),
          icon: 'open' as const,
          href,
        })),
        { label: t('DownloadPlaylist'), icon: 'download', href: link },
        {
          label: t('CopyLink'),
          icon: 'copy',
          onClick: () => void copyAndTell(externalLink(link, mediaBase).toString()),
        },
      ]}
    >
      <Icon name='playlist' />
    </Menu>
  )
}

const SelectionBar = ({ shown, selected }: { shown: Torrent[]; selected: string[] }) => {
  const { t } = useTranslation()
  const done = () => selection.set(null)
  return (
    <div className='selection' role='toolbar' aria-label={t('SelectTorrents')}>
      <b>{t('SelectedCount', { number: selected.length })}</b>
      <button type='button' onClick={() => selection.set(shown.map(({ hash }) => hash))}>
        {t('SelectAll')}
      </button>
      <button
        type='button'
        disabled={!selected.length}
        onClick={() => {
          void changeTorrents('drop', selected)
          done()
        }}
      >
        {t('Drop')}
      </button>
      <button type='button' disabled={!selected.length} onClick={() => deleting.set(selected)}>
        {t('Delete')}
      </button>
      <button type='button' onClick={done}>
        {t('Cancel')}
      </button>
    </div>
  )
}

export const Library = () => {
  const { t } = useTranslation()
  const { torrents, isOffline, isLoading } = useTorrents()
  const [category, setCategory] = useStored<string>('category', ALL)
  const [isByName, setIsByName] = useStored('isSortedByName', false)
  const text = query.use()
  const marked = selection.use()
  const action = usePlayAction()
  const runtime = useGstRuntime()
  const mediaBase = useMediaBase()
  const unfinished = useContinueWatching(torrents)
  const resumes = useMemo(() => new Map(unfinished.map(entry => [entry.torrent.hash, entry])), [unfinished])
  const shown = useMemo(
    () => shownTorrents(torrents || [], { category, query: text, isByName }),
    [torrents, category, text, isByName],
  )
  const select = useCallback((hash: string) => {
    const known = selection.get() || []
    selection.set(known.includes(hash) ? known.filter(other => other !== hash) : [...known, hash])
  }, [])

  if (isOffline || isLoading || !torrents) {
    return (
      <div className='empty'>
        {isOffline ? (
          <>
            <Icon name='server' />
            <h2 role='alert'>{t('NoServer')}</h2>
            <p>{t('NoServerHint')}</p>
          </>
        ) : (
          <Spinner />
        )}
      </div>
    )
  }

  if (!torrents.length) {
    return (
      <div className='empty'>
        <Icon name='library' />
        <h2>{t('NoTorrentsAdded')}</h2>
        <button type='button' className='button button-main' onClick={() => adding.set({})}>
          <Icon name='plus' />
          {t('AddNewTorrent')}
        </button>
      </div>
    )
  }

  const categories = countCategories(torrents)
  // the last torrent of a category may be gone
  const chips = categories.some(({ id }) => id === category) || category === ALL ? [] : [{ id: category, count: 0 }]
  const searchTrackers = () => go('search', text.trim())

  return (
    <>
      <div className='library-top'>
        <Find
          className='grow'
          label={t('FindAnywhere')}
          value={text}
          onChange={query.set}
          onKeyDown={event => event.key === 'Enter' && text.trim() && !shown.length && searchTrackers()}
        />
        <Round
          icon={isByName ? 'byName' : 'newest'}
          label={t(isByName ? 'SortedByName' : 'SortedByDate')}
          onClick={() => setIsByName(!isByName)}
        />
        <Playlist category={category} text={text} mediaBase={mediaBase} />
        <Round
          icon='check'
          label={t('SelectTorrents')}
          isPressed={Boolean(marked)}
          onClick={() => selection.set(marked ? null : [])}
        />
      </div>

      {marked ? (
        <SelectionBar
          shown={shown}
          // only what can be seen
          selected={shown.map(({ hash }) => hash).filter(hash => marked.includes(hash))}
        />
      ) : (
        !text && category === ALL && <ContinueWatching unfinished={unfinished} />
      )}

      {(categories.length > 1 || category !== ALL) && (
        <div className='chips' role='group' aria-label={t('Category')}>
          {[{ id: ALL, count: torrents.length }, ...categories, ...chips].map(({ id, count }) => (
            <button
              key={id}
              type='button'
              className='chip'
              aria-pressed={id === category}
              onClick={() => setCategory(id)}
            >
              {id === ALL ? t('All') : categoryName(id, t)}
              <b>{count}</b>
            </button>
          ))}
        </div>
      )}

      {shown.length > 0 ? (
        <div className='wall'>
          {shown.map(torrent => (
            <Card
              key={torrent.hash}
              torrent={torrent}
              resume={resumes.get(torrent.hash)}
              action={action}
              runtime={runtime}
              mediaBase={mediaBase}
              onSelect={marked ? select : undefined}
              isSelected={marked?.includes(torrent.hash)}
            />
          ))}
        </div>
      ) : (
        <div className='empty'>
          <p>{t('NothingFound')}</p>
        </div>
      )}

      {text.trim() && !marked && (
        <p className='library-more'>
          <button type='button' className={`button ${shown.length ? '' : 'button-main'}`} onClick={searchTrackers}>
            <Icon name='search' />
            {t('SearchOnTrackers', { query: text.trim() })}
          </button>
        </p>
      )}
    </>
  )
}

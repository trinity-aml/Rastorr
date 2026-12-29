import { useInfiniteQuery, useQuery, type InfiniteData } from '@tanstack/react-query'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { get, post, urls } from '~/lib/api'
import { formatDate, formatSize, parseSize } from '~/lib/format'
import { findPosters, shortTitle } from '~/lib/posters'
import { useRutor } from '~/lib/rutor'
import { useStored } from '~/lib/stored'
import { useSettings, useTorrents } from '~/lib/torrents'
import {
  hashOf,
  mergeResults,
  MOVIES,
  PAGE,
  searchTorrents,
  SERIES,
  sortResults,
  type Enabled,
  type Found,
  type Order,
  type Results,
  type Source,
} from '~/lib/torrentSearch'
import { Icon } from '~/ui/Icon'
import { Find, Round, Spinner } from '~/ui/parts'
import { address, go } from '~/ui/router'
import { createStore } from '~/ui/store'
import { toast } from '~/ui/toast'
import './search.css'

interface TrackerCategory {
  id: string
  name: string
  subcategories?: TrackerCategory[]
}

interface Capabilities {
  categories?: TrackerCategory[]
  limits?: { max?: number }
}

// The categories that are set for a tracker, and all of them
const AS_SET = 'default'
const EVERY = 'all'
// For trackers that do not say what they have
const USUAL_CATEGORIES = [
  { id: MOVIES, name: 'Movies' },
  { id: SERIES, name: 'Series' },
  { id: '3000', name: 'Music' },
  { id: '8000', name: 'Other' },
]
const ORDERS: { id: Order; name: string }[] = [
  { id: 'seeds', name: 'Torznab.SortBySeeds' },
  { id: 'size', name: 'Torznab.SortBySize' },
  { id: 'peers', name: 'Torznab.SortByPeers' },
  { id: '', name: 'Torznab.SortByNone' },
]

// The choice stays while the page is open
const chosen = createStore<{ source: Source; category: string }>({ source: 'all', category: AS_SET })

const dateOf = ({ CreateDate: date }: Found) =>
  // the server writes the year 1 if it does not know
  date && new Date(date).getFullYear() > 1990 ? formatDate(date) : ''

const linkOf = ({ Magnet, Link }: Found) => Magnet || Link || ''

const Row = ({ item, isThere }: { item: Found; isThere: boolean }) => {
  const { t } = useTranslation()
  const [state, setState] = useState<'' | 'adding' | 'added'>('')
  const isAdded = isThere || state === 'added'
  const details = [
    formatSize(parseSize(item.Size)),
    `${t('PeersOnly')}: ${item.Peer || 0}`,
    item.trackers.join(', '),
    dateOf(item),
  ]

  const add = async () => {
    const link = linkOf(item)
    if (!link) {
      toast(t('Torznab.NoLinkFound'))
      return
    }
    setState('adding')
    try {
      const poster = item.Poster || (await findPosters(shortTitle(item.Title)))[0] || ''
      await post(urls.torrents(), { action: 'add', link, title: item.Title, save_to_db: true, poster })
      setState('added')
      toast(t('Torznab.TorrentAddedSuccessfully'))
    } catch {
      setState('')
      toast(t('Torznab.FailedToAddTorrent'))
    }
  }

  return (
    <li className='found'>
      <span className='found-seeds' title={t('Seeders')}>
        {item.Seed || 0}
      </span>
      <span>
        <span className='found-title'>{item.Title}</span>
        <small>{details.filter(Boolean).join(' · ')}</small>
      </span>
      {isAdded ? (
        <a
          className='round found-there'
          href={isThere ? address('torrent', hashOf(item)) : address()}
          title={t('TorrentAdded')}
          aria-label={`${item.Title}: ${t('TorrentAdded')}`}
        >
          <Icon name='check' />
        </a>
      ) : (
        <button
          type='button'
          className='round found-add'
          title={t('Add')}
          aria-label={`${item.Title}: ${t('Add')}`}
          disabled={state === 'adding'}
          onClick={() => void add()}
        >
          <Icon name='plus' />
        </button>
      )}
    </li>
  )
}

export const Search = ({ query = '' }: { query?: string }) => {
  const { t } = useTranslation()
  const settings = useSettings()
  const { torrents } = useTorrents()
  const { source: wantedSource, category } = chosen.use()
  const [order, setOrder] = useStored<Order>('searchSort', 'seeds')
  const [isAscending, setIsAscending] = useState(false)
  const [text, setText] = useState(query)
  // the address may change without this view being opened anew
  const [lastQuery, setLastQuery] = useState(query)
  if (query !== lastQuery) {
    setLastQuery(query)
    setText(query)
  }

  const trackers = useMemo(() => (settings?.EnableTorznabSearch && settings.TorznabUrls) || [], [settings])
  const enabled: Enabled = {
    torznab: trackers.length > 0,
    rutor: Boolean(settings?.EnableRutorSearch),
    jacred: Boolean(settings?.EnableJacRedSearch),
  }
  const sources: { id: Source; name: string }[] = [
    { id: 'all', name: t('AllTrackers') },
    ...(enabled.rutor ? [{ id: 'rutor' as const, name: t('Rutor') }] : []),
    ...(enabled.jacred ? [{ id: 'jacred' as const, name: 'JacRed' }] : []),
    ...trackers.map(({ Name, Host }, index) => ({ id: index, name: Name || Host })),
  ]
  const hasSources = sources.length > 1
  // it may have been switched off since
  const source = sources.some(({ id }) => id === wantedSource) ? wantedSource : 'all'
  const isTracker = typeof source === 'number'

  const hasRutor = enabled.rutor && (source === 'all' || source === 'rutor')
  const { rutor, isAsking: isAskingRutor } = useRutor(hasRutor)
  // the server does not have its list yet
  const isRutorMissing = Boolean(rutor && !rutor.torrents)
  const hasOthers = source !== 'rutor' && (enabled.torznab || enabled.jacred)

  const { data: capabilities, isLoading: isAsking } = useQuery({
    queryKey: ['capabilities', isTracker ? trackers[source] : ''],
    queryFn: ({ signal }) => get<Capabilities>(urls.torznabCaps(), { index: source }, signal),
    enabled: isTracker,
    staleTime: Infinity,
    retry: false,
  })
  const categories = capabilities?.categories
    ? capabilities.categories.flatMap(({ subcategories = [], ...main }) => [
        main,
        ...subcategories.map(({ id, name }) => ({ id, name: `– ${name}` })),
      ])
    : USUAL_CATEGORIES.map(({ id, name }) => ({ id, name: t(name) }))
  const hasCategories = isTracker || (source === 'all' && enabled.torznab)

  const limit = Math.min(capabilities?.limits?.max || PAGE, PAGE)
  const search = ['search', query, source, hasCategories ? category : AS_SET, trackers, enabled, limit]
  const { data, isFetching, isError, isFetchingNextPage, hasNextPage, fetchNextPage, refetch } = useInfiniteQuery({
    // it is searched again once the list of RuTor is there, and what the others have found stays until then
    queryKey: [...search, isRutorMissing],
    placeholderData: (known: InfiniteData<Results, number> | undefined, last?: { queryKey: readonly unknown[] }) =>
      JSON.stringify(last?.queryKey.slice(0, -1)) === JSON.stringify(search) ? known : undefined,
    queryFn: ({ pageParam: offset, signal }) =>
      searchTorrents({
        query,
        source,
        enabled,
        category: category === EVERY ? '' : category === AS_SET ? undefined : category,
        offset,
        limit,
        signal,
      }),
    initialPageParam: 0,
    getNextPageParam: (last, _, offset) => (last.hasMore ? offset + limit : undefined),
    enabled: Boolean(query && settings && hasSources && !isAsking && !isAskingRutor),
    // going back to the list shows it as it was
    staleTime: 10 * 60_000,
    gcTime: 10 * 60_000,
    retry: false,
  })

  const found = useMemo(() => mergeResults((data?.pages || []).map(({ results }) => results)), [data])
  const results = useMemo(() => sortResults(found, order, isAscending), [found, order, isAscending])
  const failed = [...new Set((data?.pages || []).flatMap(page => page.failed))]
  const hashes = useMemo(() => new Set((torrents || []).map(({ hash }) => hash)), [torrents])

  const start = () => {
    const wanted = text.trim()
    if (!wanted) return
    if (wanted === query) void refetch()
    else go('search', wanted)
  }

  return (
    <>
      <h1 className='hidden-text'>{t('Torznab.SearchTorrents')}</h1>
      <form
        className='row search-top'
        role='search'
        onSubmit={event => {
          event.preventDefault()
          start()
        }}
      >
        <Find
          className='grow'
          label={t('Torznab.SearchMoviesShows')}
          value={text}
          autoFocus={!query}
          onChange={setText}
        />
        <button type='submit' className='button button-main' disabled={!text.trim() || (settings && !hasSources)}>
          {t('Search')}
        </button>
      </form>

      {settings && !hasSources && (
        <div className='empty'>
          <p>{t('Torznab.NoSources')}</p>
          <a className='button button-main' href={address('settings', 'search')}>
            {t('SettingsDialog.Settings')}
          </a>
        </div>
      )}

      {hasSources && (
        <div className='chips' role='group' aria-label={t('Tracker')}>
          {sources.map(({ id, name }) => (
            <button
              key={id}
              type='button'
              className='chip'
              aria-pressed={id === source}
              onClick={() => chosen.set({ source: id, category: AS_SET })}
            >
              {name}
            </button>
          ))}
        </div>
      )}

      {(hasCategories || found.length > 0) && hasSources && (
        <div className='row search-choice'>
          {hasCategories && (
            <select
              className='input'
              aria-label={t('Category')}
              value={category}
              onChange={event => chosen.set({ source, category: event.target.value })}
            >
              <option value={AS_SET}>
                {t('Category')}: {t('Torznab.LabelDefault')}
              </option>
              <option value={EVERY}>{t('Torznab.LabelAll')}</option>
              {categories.map(({ id, name }) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
            </select>
          )}
          {found.length > 0 && (
            <>
              <select
                className='input'
                aria-label={t('Torznab.SortBy')}
                value={order}
                onChange={event => setOrder(event.target.value as Order)}
              >
                {ORDERS.map(({ id, name }) => (
                  <option key={id} value={id}>
                    {t('Torznab.SortBy')}: {t(name)}
                  </option>
                ))}
              </select>
              {order && (
                <Round
                  icon={isAscending ? 'rising' : 'falling'}
                  label={t(isAscending ? 'Torznab.SortAscending' : 'Torznab.SortDescending')}
                  onClick={() => setIsAscending(!isAscending)}
                />
              )}
              <small>{t('FoundCount', { number: found.length })}</small>
            </>
          )}
        </div>
      )}

      {rutor && isRutorMissing && (
        <p className={`note ${rutor.loading ? '' : 'note-bad'}`} role='status'>
          {rutor.loading ? t('RutorLoading') : t('RutorUnavailable', { error: rutor.error })}
        </p>
      )}
      {failed.length > 0 && (
        <p className='note note-bad' role='status'>
          {t('Torznab.NoAnswer', { names: failed.join(', ') })}
        </p>
      )}
      {isError && !isFetching && (
        <p className='note note-bad' role='alert'>
          {t('Torznab.SearchFailed')}
        </p>
      )}

      {results.length > 0 && (
        <ul className='files' aria-label={t('Torznab.SearchTorrents')}>
          {results.map((item, index) => {
            const hash = hashOf(item)
            return <Row key={hash || linkOf(item) || index} item={item} isThere={Boolean(hash) && hashes.has(hash)} />
          })}
        </ul>
      )}
      {data && !found.length && !isFetching && !(isRutorMissing && (rutor?.loading || !hasOthers)) && (
        <div className='empty'>
          <p>{t('Torznab.NoResultsFound')}</p>
        </div>
      )}
      {isFetching && <Spinner />}
      {hasNextPage && !isFetchingNextPage && (
        <p className='library-more'>
          <button type='button' className='button' onClick={() => void fetchNextPage()}>
            {t('Torznab.LoadMore')}
          </button>
        </p>
      )}
    </>
  )
}

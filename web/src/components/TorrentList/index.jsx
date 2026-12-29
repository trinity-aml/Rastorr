import { useCallback, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { TORRENT_CATEGORIES } from 'components/categories'
import TorrentCard from 'components/TorrentCard'
import Chip from '@material-ui/core/Chip'
import CircularProgress from '@material-ui/core/CircularProgress'
import IconButton from '@material-ui/core/IconButton'
import TextField from '@material-ui/core/TextField'
import Typography from '@material-ui/core/Typography'
import PlaylistAddCheckIcon from '@material-ui/icons/PlaylistAddCheck'
import SearchIcon from '@material-ui/icons/Search'
import { TorrentListWrapper, CenteredGrid } from 'components/App/style'

import AddFirstTorrent from './AddFirstTorrent'
import LibraryPlaylist from './LibraryPlaylist'
import NoServerConnection from './NoServerConnection'
import SelectionBar from './SelectionBar'
import { ListToolbar, SearchFieldWrapper } from './style'

export default function TorrentList({
  isOffline,
  isLoading,
  sortABC,
  torrents,
  sortCategory,
  onShowAll,
  // what was not watched to the end
  unfinished,
}) {
  const { t } = useTranslation()
  const [search, setSearch] = useState('')
  // Hashes, or null while nothing is to be selected
  const [selection, setSelection] = useState(null)
  const resumes = useMemo(() => new Map(unfinished.map(entry => [entry.torrent.hash, entry])), [unfinished])
  const sortedTorrents = useMemo(() => {
    if (!torrents) return []
    const query = search.trim().toLowerCase()
    const filtered = torrents.filter(
      torrent =>
        (sortCategory === 'all' || torrent.category === sortCategory) &&
        (!query || [torrent.title, torrent.name].some(name => (name || '').toLowerCase().includes(query))),
    )

    if (sortABC) {
      return [...filtered].sort((a, b) => (a.title || '').localeCompare(b.title || '') || a.hash.localeCompare(b.hash))
    }

    // Default: keep API order but stabilize by hash to prevent jumping
    return [...filtered].sort((a, b) => {
      const tsA = a.timestamp || 0
      const tsB = b.timestamp || 0
      if (tsA !== tsB) return tsB - tsA
      return a.hash.localeCompare(b.hash)
    })
  }, [torrents, sortCategory, sortABC, search])

  const toggle = useCallback(
    hash =>
      setSelection(hashes => (hashes.includes(hash) ? hashes.filter(other => other !== hash) : [...hashes, hash])),
    [],
  )

  if (isLoading || isOffline || !torrents?.length) {
    return (
      <CenteredGrid>
        {isOffline ? (
          <NoServerConnection />
        ) : isLoading ? (
          <CircularProgress color='secondary' />
        ) : (
          !torrents.length && <AddFirstTorrent />
        )}
      </CenteredGrid>
    )
  }

  const categoryName = () => {
    const known = TORRENT_CATEGORIES.find(({ key }) => key === sortCategory)
    return known ? t(known.name) : sortCategory || t('Uncategorized')
  }

  return (
    <TorrentListWrapper>
      <ListToolbar>
        {selection ? (
          <SelectionBar
            // only what can be seen
            selected={sortedTorrents.map(({ hash }) => hash).filter(hash => selection.includes(hash))}
            onSelectAll={() => setSelection(sortedTorrents.map(({ hash }) => hash))}
            onDone={() => setSelection(null)}
          />
        ) : (
          <>
            <SearchFieldWrapper>
              <SearchIcon color='action' />
              <TextField
                id='torrent-search'
                type='search'
                label={t('Search')}
                value={search}
                onChange={event => setSearch(event.target.value)}
                variant='outlined'
                size='small'
                fullWidth
              />
            </SearchFieldWrapper>
            {sortCategory !== 'all' && <Chip label={categoryName()} onDelete={onShowAll} color='primary' />}
            <LibraryPlaylist category={sortCategory} search={search} />
            <IconButton
              title={t('SelectTorrents')}
              aria-label={t('SelectTorrents')}
              onClick={() => setSelection([])}
              edge='end'
            >
              <PlaylistAddCheckIcon />
            </IconButton>
          </>
        )}
      </ListToolbar>

      {!sortedTorrents.length && <Typography style={{ gridColumn: '1 / -1' }}>{t('NothingFound')}</Typography>}

      {sortedTorrents.map(torrent => (
        <TorrentCard
          key={torrent.hash}
          torrent={torrent}
          resume={resumes.get(torrent.hash)}
          onSelect={selection ? toggle : undefined}
          isSelected={Boolean(selection?.includes(torrent.hash))}
        />
      ))}
    </TorrentListWrapper>
  )
}

import { useState, useEffect, useMemo, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery } from 'react-query'
import axios from 'axios'
import {
  TextField,
  Button,
  List,
  ListItem,
  ListItemText,
  CircularProgress,
  Typography,
  Divider,
  ListItemSecondaryAction,
  IconButton,
  Snackbar,
  useMediaQuery,
  Select,
  MenuItem,
  FormControl,
  InputLabel,
} from '@material-ui/core'
import { Check as CheckIcon, CloudDownload as DownloadIcon, ArrowUpward, ArrowDownward } from '@material-ui/icons'
import { torrentsHost, settingsHost, torznabCapsHost } from 'utils/Hosts'
import { EVERYWHERE, hashOf, mergeResults, MOVIES, PAGE, searchTorrents, SERIES } from 'utils/torrentSearch'
import useOnStandaloneAppOutsideClick from 'utils/useOnStandaloneAppOutsideClick'
import { StyledDialog, StyledHeader } from 'style/CustomMaterialUiStyles'
import useStoredState from 'utils/useStoredState'
import { parseSizeToBytes, formatSizeToClassicUnits, getTorrents } from 'utils/Utils'
import { getMoviePosters, shortenTitleForPosterSearch } from 'components/Add/helpers'

import { Content } from './style'

// The category that is set for a tracker, and all of them
const AS_SET = 'default'
const ALL = 'all'
// For trackers that do not say what they have
const USUAL_CATEGORIES = [
  { id: MOVIES, name: 'Movies' },
  { id: SERIES, name: 'Series' },
  { id: '3000', name: 'Music' },
  { id: '8000', name: 'Other' },
]

const categoryOf = chosen => {
  if (chosen === AS_SET) return undefined
  return chosen === ALL ? '' : chosen
}

const hashesOf = torrents => (torrents || []).map(({ hash }) => hash)

const dateOf = ({ CreateDate }) => {
  const date = new Date(CreateDate)
  // the server writes the year 1 if it does not know
  return date.getFullYear() > 1990 ? date.toLocaleDateString() : ''
}

export default function SearchDialog({ handleClose }) {
  const { t } = useTranslation()
  const [query, setQuery] = useState('')
  const [results, setResults] = useState([])
  const [loading, setLoading] = useState(false)
  const [searched, setSearched] = useState(false)
  const [adding, setAdding] = useState(false)
  const [successMsg, setSuccessMsg] = useState('')
  const [errorMsg, setErrorMsg] = useState('')
  const [trackers, setTrackers] = useState([])
  // null until the settings are there
  const [enabled, setEnabled] = useState(null)
  const [selectedTracker, setSelectedTracker] = useState(EVERYWHERE)
  const [category, setCategory] = useState(AS_SET)
  // what the chosen tracker can do
  const [capabilities, setCapabilities] = useState(null)
  const [failed, setFailed] = useState([])
  const [hasMore, setHasMore] = useState(false)
  const requestRef = useRef(null)
  const offsetRef = useRef(0)
  const { data: addedHashes } = useQuery('torrents', getTorrents, { select: hashesOf, notifyOnChangeProps: ['data'] })
  const [sortField, setSortField] = useStoredState('searchSort', 'seeds') // '', 'size', 'seeds', 'peers'
  const [sortDirection, setSortDirection] = useState('desc') // 'asc' or 'desc'
  const fullScreen = useMediaQuery('@media (max-width:930px)')
  const isMobile = useMediaQuery('(max-width:600px)')
  const ref = useOnStandaloneAppOutsideClick(handleClose)

  useEffect(() => {
    axios
      .post(settingsHost(), { action: 'get' })
      .then(({ data }) => {
        if (data) {
          const urls = data.EnableTorznabSearch ? data.TorznabUrls || [] : []
          setTrackers(urls)
          setEnabled({
            torznab: urls.length > 0,
            rutor: Boolean(data.EnableRutorSearch),
            jacred: Boolean(data.EnableJacRedSearch),
          })
        }
      })
      .catch(() => {})
  }, [])

  useEffect(() => () => requestRef.current?.abort(), [])

  const isTracker = typeof selectedTracker === 'number' && selectedTracker !== EVERYWHERE

  useEffect(() => {
    setCategory(AS_SET)
    setHasMore(false)
    setCapabilities(null)
    if (!isTracker) return undefined
    const request = new AbortController()
    axios
      .get(torznabCapsHost(), { params: { index: selectedTracker }, signal: request.signal })
      .then(({ data }) => setCapabilities(data))
      // then it has the usual ones
      .catch(() => {})
    return () => request.abort()
  }, [selectedTracker, isTracker])

  const categories = capabilities?.categories
    ? capabilities.categories.flatMap(({ subcategories, ...main }) => [
        main,
        ...(subcategories || []).map(sub => ({ ...sub, isSub: true })),
      ])
    : USUAL_CATEGORIES.map(({ id, name }) => ({ id, name: t(name) }))
  const hasCategories = isTracker || (selectedTracker === EVERYWHERE && enabled?.torznab)
  const hasSources = enabled && Object.values(enabled).some(Boolean)

  const handleSearch = async ({ isNextPage = false, category: chosen = category } = {}) => {
    if (!query.trim() || !hasSources) return
    // what is asked now is not wanted any more
    requestRef.current?.abort()
    const request = new AbortController()
    requestRef.current = request
    const limit = Math.min(capabilities?.limits?.max || PAGE, PAGE)
    const offset = isNextPage ? offsetRef.current + limit : 0
    setLoading(true)
    setSearched(true)
    setFailed([])
    if (!isNextPage) {
      setResults([])
      setHasMore(false)
    }
    try {
      const found = await searchTorrents({
        query: query.trim(),
        source: selectedTracker,
        enabled,
        category: categoryOf(chosen),
        offset,
        limit,
        signal: request.signal,
      })
      if (request.signal.aborted) return
      offsetRef.current = offset
      setResults(known => (isNextPage ? mergeResults([known, found.results]) : found.results))
      setFailed(found.failed)
      setHasMore(Boolean(found.hasMore))
    } catch (error) {
      if (!request.signal.aborted) setErrorMsg(t('Torznab.SearchFailed'))
    } finally {
      if (!request.signal.aborted) setLoading(false)
    }
  }

  const handleKeyDown = e => {
    if (e.key === 'Enter') {
      handleSearch()
    }
  }

  const handleAdd = async item => {
    setAdding(true)
    try {
      const link = item.Magnet || item.Link
      if (!link) {
        setErrorMsg(t('Torznab.NoLinkFound'))
        return
      }
      let poster = item.Poster
      if (!poster && item.Title) {
        const query = shortenTitleForPosterSearch(item.Title)
        if (query) {
          const urlList = await getMoviePosters(query, 'en')
          const [firstPosterUrl] = urlList || []
          if (firstPosterUrl) poster = firstPosterUrl
        }
      }
      await axios.post(torrentsHost(), {
        action: 'add',
        link,
        title: item.Title,
        save_to_db: true,
        poster: poster || '',
      })
      setSuccessMsg(t('Torznab.TorrentAddedSuccessfully'))
    } catch (error) {
      setErrorMsg(t('Torznab.FailedToAddTorrent'))
    } finally {
      setAdding(false)
    }
  }

  const handleAlertClose = (event, reason) => {
    if (reason === 'clickaway') {
      return
    }
    setSuccessMsg('')
    setErrorMsg('')
  }

  const toggleSortDirection = () => {
    setSortDirection(prev => (prev === 'asc' ? 'desc' : 'asc'))
  }

  const sortedResults = useMemo(() => {
    if (!sortField || results.length === 0) return results

    const sorted = [...results].sort((a, b) => {
      let aVal
      let bVal

      switch (sortField) {
        case 'size':
          aVal = parseSizeToBytes(a.Size || '0')
          bVal = parseSizeToBytes(b.Size || '0')
          break
        case 'seeds':
          aVal = a.Seed || 0
          bVal = b.Seed || 0
          break
        case 'peers':
          aVal = a.Peer || 0
          bVal = b.Peer || 0
          break
        default:
          return 0
      }

      if (aVal === bVal) return 0
      return sortDirection === 'asc' ? (aVal < bVal ? -1 : 1) : aVal > bVal ? -1 : 1
    })

    return sorted
  }, [results, sortField, sortDirection])

  return (
    <StyledDialog open onClose={handleClose} fullScreen={fullScreen} fullWidth maxWidth='md' ref={ref}>
      <StyledHeader>{t('Torznab.SearchTorrents')}</StyledHeader>
      <Content>
        <div style={{ padding: '20px' }}>
          <div
            style={{
              display: 'flex',
              gap: '8px',
              marginBottom: '20px',
              alignItems: 'flex-start',
              flexWrap: fullScreen ? 'wrap' : 'nowrap',
            }}
          >
            <FormControl
              variant='outlined'
              size='small'
              style={{
                minWidth: 150,
                flex: fullScreen ? '1 1 100%' : '0 0 auto',
              }}
            >
              <InputLabel>{t('Tracker')}</InputLabel>
              <Select value={selectedTracker} onChange={e => setSelectedTracker(e.target.value)} label={t('Tracker')}>
                <MenuItem value={EVERYWHERE}>{t('AllTrackers')}</MenuItem>
                {enabled?.rutor && <MenuItem value='rutor'>{t('Rutor')}</MenuItem>}
                {enabled?.jacred && <MenuItem value='jacred'>JacRed</MenuItem>}
                {trackers.map((tracker, index) => (
                  <MenuItem key={`${tracker.Host}-${tracker.Key}`} value={index}>
                    {tracker.Name || tracker.Host}
                  </MenuItem>
                ))}
              </Select>
            </FormControl>
            {hasCategories && (
              <FormControl
                variant='outlined'
                size='small'
                style={{
                  minWidth: 150,
                  flex: fullScreen ? '1 1 100%' : '0 0 auto',
                }}
              >
                <InputLabel>{t('Category')}</InputLabel>
                <Select
                  value={category}
                  onChange={event => {
                    setCategory(event.target.value)
                    if (searched) handleSearch({ category: event.target.value })
                  }}
                  label={t('Category')}
                >
                  <MenuItem value={AS_SET}>{t('Torznab.LabelDefault')}</MenuItem>
                  <MenuItem value={ALL}>{t('Torznab.LabelAll')}</MenuItem>
                  {categories.map(({ id, name, isSub }) => (
                    <MenuItem key={id} value={id} style={isSub ? { paddingLeft: 32 } : undefined}>
                      {name}
                    </MenuItem>
                  ))}
                </Select>
              </FormControl>
            )}
            <TextField
              label={t('Search')}
              value={query}
              onChange={e => setQuery(e.target.value)}
              onKeyDown={handleKeyDown}
              variant='outlined'
              size='small'
              fullWidth
              placeholder={t('Torznab.SearchMoviesShows')}
              autoFocus
            />
            <Button
              variant='contained'
              color='primary'
              onClick={() => handleSearch()}
              disabled={loading || !hasSources}
              style={{
                minWidth: fullScreen ? '80px' : '100px',
                height: '40px',
              }}
            >
              {loading ? <CircularProgress size={24} color='inherit' /> : t('Search')}
            </Button>
          </div>

          {enabled && !hasSources && (
            <Typography align='center' color='textSecondary'>
              {t('Torznab.NoSources')}
            </Typography>
          )}

          {failed.length > 0 && (
            <Typography role='status' variant='body2' color='error' gutterBottom>
              {t('Torznab.NoAnswer', { names: failed.join(', ') })}
            </Typography>
          )}

          {searched && results.length > 0 && (
            <div
              style={{
                display: 'flex',
                gap: isMobile ? '8px' : '4px',
                marginBottom: '16px',
                alignItems: 'center',
                padding: isMobile ? '12px 8px' : '8px 12px',
                backgroundColor: 'rgba(0, 0, 0, 0.02)',
                borderRadius: '4px',
                border: '1px solid rgba(0, 0, 0, 0.08)',
                flexWrap: isMobile ? 'wrap' : 'nowrap',
              }}
            >
              <FormControl
                variant='outlined'
                size='small'
                style={{
                  minWidth: isMobile ? '100%' : 140,
                  flexShrink: 0,
                  flex: isMobile ? '1 1 100%' : '0 0 auto',
                }}
              >
                <InputLabel>{t('Torznab.SortBy')}</InputLabel>
                <Select value={sortField} onChange={e => setSortField(e.target.value)} label={t('Torznab.SortBy')}>
                  <MenuItem value=''>{t('Torznab.SortByNone')}</MenuItem>
                  <MenuItem value='size'>{t('Torznab.SortBySize')}</MenuItem>
                  <MenuItem value='seeds'>{t('Torznab.SortBySeeds')}</MenuItem>
                  <MenuItem value='peers'>{t('Torznab.SortByPeers')}</MenuItem>
                </Select>
              </FormControl>
              {sortField && (
                <IconButton
                  size='small'
                  onClick={toggleSortDirection}
                  title={sortDirection === 'asc' ? t('Torznab.SortAscending') : t('Torznab.SortDescending')}
                  style={{
                    marginLeft: isMobile ? 'auto' : '4px',
                    padding: '8px',
                  }}
                >
                  {sortDirection === 'asc' ? <ArrowUpward /> : <ArrowDownward />}
                </IconButton>
              )}
            </div>
          )}

          <div style={{ overflowY: 'auto', maxHeight: 'calc(100vh - 200px)' }}>
            {searched && results.length === 0 && !loading && (
              <Typography align='center' variant='body1' color='textSecondary'>
                {t('Torznab.NoResultsFound')}
              </Typography>
            )}

            <List>
              {sortedResults.map((item, index) => {
                const sizeBytes = parseSizeToBytes(item.Size || '0')
                const formattedSize = formatSizeToClassicUnits(sizeBytes)
                const isAdded = Boolean(addedHashes?.includes(hashOf(item)))
                return (
                  <div key={item.Hash || item.Link || index}>
                    <ListItem button disabled={adding} onClick={() => !isAdded && handleAdd(item)}>
                      <ListItemText
                        primary={item.Title}
                        secondary={
                          <>
                            <Typography component='span' variant='body2' color='textPrimary'>
                              {formattedSize}
                            </Typography>
                            {[`S: ${item.Seed || 0} P: ${item.Peer || 0}`, item.trackers?.join(', '), dateOf(item)]
                              .filter(Boolean)
                              .map(text => ` • ${text}`)}
                          </>
                        }
                        primaryTypographyProps={{
                          style: {
                            whiteSpace: isMobile ? 'normal' : 'inherit',
                            fontSize: isMobile ? '0.9rem' : 'inherit',
                          },
                        }}
                        secondaryTypographyProps={{
                          style: {
                            fontSize: isMobile ? '0.75rem' : 'inherit',
                          },
                        }}
                      />
                      <ListItemSecondaryAction>
                        <IconButton
                          edge='end'
                          aria-label={t(isAdded ? 'TorrentAdded' : 'Add')}
                          onClick={() => handleAdd(item)}
                          disabled={adding || isAdded}
                          size={isMobile ? 'small' : 'medium'}
                        >
                          {isAdded ? <CheckIcon /> : <DownloadIcon color='secondary' />}
                        </IconButton>
                      </ListItemSecondaryAction>
                    </ListItem>
                    <Divider component='li' />
                  </div>
                )
              })}
            </List>

            {hasMore && (
              <Button
                onClick={() => handleSearch({ isNextPage: true })}
                disabled={loading}
                variant='outlined'
                fullWidth
              >
                {t('Torznab.LoadMore')}
              </Button>
            )}
          </div>
        </div>
      </Content>

      <Snackbar open={!!successMsg} autoHideDuration={1500} onClose={handleAlertClose} message={successMsg} />
      <Snackbar open={!!errorMsg} autoHideDuration={1500} onClose={handleAlertClose} message={errorMsg} />

      <div
        style={{
          padding: '16px',
          display: 'flex',
          justifyContent: 'flex-end',
          borderTop: '1px solid rgba(0,0,0,0.12)',
        }}
      >
        <Button onClick={handleClose} color='secondary' variant='outlined'>
          {t('Close')}
        </Button>
      </div>
    </StyledDialog>
  )
}

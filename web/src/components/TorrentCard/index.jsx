import { forwardRef, memo, useEffect, useRef, useState } from 'react'
import {
  Audiotrack as AudiotrackIcon,
  UnfoldMore as UnfoldMoreIcon,
  PlayArrow as PlayArrowIcon,
  Close as CloseIcon,
  Delete as DeleteIcon,
  Check as CheckIcon,
  CheckBox as CheckBoxIcon,
  CheckBoxOutlineBlank as CheckBoxOutlineBlankIcon,
  ErrorOutline as ErrorOutlineIcon,
} from '@material-ui/icons'
import { getPeerString, humanizeSize, humanizeSpeed, removeRedundantCharacters } from 'utils/Utils'
import { playlistTorrHost, torrentsHost, viewedHost } from 'utils/Hosts'
import { NoImageIcon } from 'icons'
import DialogTorrentDetailsContent from 'components/DialogTorrentDetailsContent'
import Dialog from '@material-ui/core/Dialog'
import Slide from '@material-ui/core/Slide'
import {
  Button,
  CircularProgress,
  DialogActions,
  DialogTitle,
  ListItemIcon,
  ListItemText,
  Menu,
  MenuItem,
  Snackbar,
  useMediaQuery,
  useTheme,
} from '@material-ui/core'
import axios from 'axios'
import ptt from 'parse-torrent-title'
import { useTranslation } from 'react-i18next'
import AddDialog from 'components/Add/AddDialog'
import { StyledDialog } from 'style/CustomMaterialUiStyles'
import useOnStandaloneAppOutsideClick from 'utils/useOnStandaloneAppOutsideClick'
import { useBooleanPlayerPreference } from 'utils/PlayerPreferences'
import { GETTING_INFO, IN_DB, CLOSED, PRELOAD, WORKING } from 'torrentStates'
import { TORRENT_CATEGORIES } from 'components/categories'
import VideoPlayer from 'components/VideoPlayer'
import { isFilePlayable } from 'components/DialogTorrentDetailsContent/helpers'
import { gstreamerMasterUrl, gstreamerProbeUrl, useGStreamerRuntime } from 'utils/GStreamer'
import { audioTrackLabel, audioTrackNumber, audioTracksOf } from 'utils/audioTracks'
import { useExternalMediaBase } from 'utils/MediaBase'
import { COPY_LINK, playOutside, usePlayAction } from 'utils/playAction'
import { shortTime } from 'utils/time'
import { canPlayHere, episodeLabel, playerOf, torrentFiles } from 'utils/torrentFiles'
import { vlcLink } from 'utils/Vlc'

import {
  ResumeButton,
  SelectButton,
  StatusIndicators,
  StyledButton,
  TorrentCard,
  TorrentCardButtons,
  TorrentCardDescription,
  TorrentCardPoster,
} from './style'

const Transition = forwardRef((props, ref) => <Slide direction='up' ref={ref} {...props} />)

const wait = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds))

const requestTorrentFiles = async (hash, isActive, attemptsLeft = 60) => {
  const { data: status } = await axios.post(torrentsHost(), { action: 'get', hash })
  const files = status?.file_stats || []
  if (!isActive() || files.length || attemptsLeft <= 1) return files

  await wait(1000)
  if (!isActive()) return []
  return requestTorrentFiles(hash, isActive, attemptsLeft - 1)
}

const sameFileList = (left, right) => {
  const leftFiles = left || []
  const rightFiles = right || []
  return (
    leftFiles.length === rightFiles.length &&
    leftFiles.every((file, index) => {
      const other = rightFiles[index]
      return file.id === other?.id && file.path === other.path && file.length === other.length
    })
  )
}

// `resume` is what was not watched to the end: `{ file, position }`. With `onSelect` the card can only be
// selected.
const Torrent = ({ torrent, resume, onSelect, isSelected }) => {
  const { t } = useTranslation()
  const [isDetailedInfoOpened, setIsDetailedInfoOpened] = useState(false)
  const [isDeleteTorrentOpened, setIsDeleteTorrentOpened] = useState(false)
  const [unsupportedPlayers, setUnsupportedPlayers] = useState({})
  const [episodeMenuAnchor, setEpisodeMenuAnchor] = useState(null)
  const [viewedHistory, setViewedHistory] = useState(null)
  const [selectedPlayer, setSelectedPlayer] = useState(null)
  const [resolvedFileList, setResolvedFileList] = useState([])
  const [isResolvingPlayers, setIsResolvingPlayers] = useState(false)
  const [playerResolveFailed, setPlayerResolveFailed] = useState(false)
  const [openEpisodeMenuAfterResolve, setOpenEpisodeMenuAfterResolve] = useState(false)
  const [audioTracksByFile, setAudioTracksByFile] = useState({})
  const [audioMenuAnchor, setAudioMenuAnchor] = useState(null)
  const [audioMenuPlayer, setAudioMenuPlayer] = useState(null)
  const [isResolvingAudio, setIsResolvingAudio] = useState(false)
  const [isCopied, setIsCopied] = useState(false)
  const playAction = usePlayAction()
  const isVlcUsed = useBooleanPlayerPreference('isVlcUsed')
  const showQuickVlcButton = useBooleanPlayerPreference('showQuickVlcButton')
  const isMounted = useRef(true)
  const episodeButtonRef = useRef(null)
  const audioButtonRef = useRef(null)
  const gstRuntime = useGStreamerRuntime()
  const mediaBase = useExternalMediaBase()

  useEffect(
    () => () => {
      isMounted.current = false
    },
    [],
  )

  const theme = useTheme()
  const fullScreen = useMediaQuery(theme.breakpoints.down('md'))

  const openDetailedInfo = () => setIsDetailedInfoOpened(true)
  const closeDetailedInfo = () => setIsDetailedInfoOpened(false)
  const openDeleteTorrentAlert = () => setIsDeleteTorrentOpened(true)
  const closeDeleteTorrentAlert = () => setIsDeleteTorrentOpened(false)

  const {
    title,
    name,
    category,
    poster,
    torrent_size: torrentSize,
    download_speed: downloadSpeed,
    hash,
    stat,
  } = torrent

  useEffect(() => {
    if (!episodeMenuAnchor) return undefined
    let active = true
    setViewedHistory(null)
    axios.post(viewedHost(), { action: 'list', hash }).then(
      ({ data: history }) => {
        if (!active) return
        // A null response is the API's empty history. Other malformed responses stay unknown.
        if (history != null && (!Array.isArray(history) || history.some(item => !Number.isInteger(item?.file_index)))) {
          setViewedHistory({ hash, anchor: episodeMenuAnchor, failed: true })
          return
        }
        setViewedHistory({ hash, anchor: episodeMenuAnchor, ids: (history || []).map(item => item.file_index) })
      },
      () => {
        if (active) setViewedHistory({ hash, anchor: episodeMenuAnchor, failed: true })
      },
    )
    // Invalidate pending responses on close, a different torrent, or unmount.
    return () => {
      active = false
    }
  }, [episodeMenuAnchor, hash])

  const currentHistory =
    viewedHistory?.hash === hash && viewedHistory?.anchor === episodeMenuAnchor ? viewedHistory : null

  const dropTorrent = () => axios.post(torrentsHost(), { action: 'drop', hash })
  const deleteTorrent = () => axios.post(torrentsHost(), { action: 'rem', hash })

  const getParsedTitle = () => {
    const parse = key => ptt.parse(title || '')?.[key] || ptt.parse(name || '')?.[key]

    const titleStrings = []

    let parsedTitle = removeRedundantCharacters(parse('title'))
    const parsedYear = parse('year')
    const parsedResolution = parse('resolution')
    if (parsedTitle) titleStrings.push(parsedTitle)
    if (parsedYear) titleStrings.push(`(${parsedYear})`)
    if (parsedResolution) titleStrings.push(`[${parsedResolution}]`)
    parsedTitle = titleStrings.join(' ')
    return { parsedTitle }
  }
  const { parsedTitle } = getParsedTitle()

  const [isEditDialogOpen, setIsEditDialogOpen] = useState(false)
  const handleClickOpenEditDialog = () => setIsEditDialogOpen(true)
  const handleCloseEditDialog = () => setIsEditDialogOpen(false)

  const fullPlaylistLink = `${playlistTorrHost()}/${encodeURIComponent(parsedTitle || 'file')}.m3u?link=${hash}&m3u`

  const detailedInfoDialogRef = useOnStandaloneAppOutsideClick(closeDetailedInfo)
  // main categories
  const catIndex = TORRENT_CATEGORIES.findIndex(e => e.key === category)
  const catArray = TORRENT_CATEGORIES.find(e => e.key === category)
  const listedFiles = torrentFiles(torrent)
  const fileList = listedFiles.length ? listedFiles : resolvedFileList
  const playableVideoList = fileList.filter(({ path }) => isFilePlayable(path))
  const createPlayer = (file, index) => ({
    ...file,
    ...playerOf(hash, file, gstRuntime),
    label: episodeLabel(file.path, index),
  })
  const players = playableVideoList.map(createPlayer)
  // other programs play everything
  const availablePlayers = playAction
    ? players
    : players.filter(player => canPlayHere(player) && !unsupportedPlayers[player.key])
  const singlePlayer = players.length === 1 ? players[0] : null

  const playInOther = ({ downloadSrc }) => {
    playOutside(playAction, downloadSrc, mediaBase)
    setIsCopied(playAction === COPY_LINK)
  }

  const goOn = event => {
    // the poster below opens another dialog
    event.stopPropagation()
    setSelectedPlayer({ ...createPlayer(resume.file, 0), playerTitle: title || name })
  }

  const openSingleFileInVlc = () => {
    if (!singlePlayer) return
    window.location.href = vlcLink(singlePlayer.downloadSrc, mediaBase)
  }
  const audioMenuTracks = audioMenuPlayer ? audioTracksByFile[audioMenuPlayer.id] || [] : []

  const playerWithAudio = (player, audio) => ({
    ...player,
    key: `${player.key}:audio:${audio}`,
    videoSrc: gstreamerMasterUrl(hash, player.id, audio),
    audio,
    playerTitle: title || player.label,
  })

  // Play a file with the default audio: the single track's own index when there
  // is exactly one, or -1 (let the server pick per AudioLang) when there is none.
  const playWithDefaultAudio = (player, tracks) => {
    setSelectedPlayer(playerWithAudio(player, tracks.length === 1 ? audioTrackNumber(tracks[0], -1) : -1))
  }

  const showAudioTracks = (player, tracks, anchor) => {
    // Only offer the picker when there's an actual choice (2+ audio tracks);
    // 0 or 1 track just plays with the default track.
    if (tracks.length <= 1) {
      playWithDefaultAudio(player, tracks)
      return
    }
    setAudioMenuPlayer(player)
    const target = anchor || audioButtonRef.current || episodeButtonRef.current
    if (target) {
      setAudioMenuAnchor(target)
    } else {
      window.requestAnimationFrame(() => {
        if (isMounted.current) setAudioMenuAnchor(audioButtonRef.current || episodeButtonRef.current)
      })
    }
  }

  // Probe a file's audio tracks, retrying while the probe fails. On a cold
  // torrent the file head isn't cached yet, so the first probe (which reads the
  // container header off the stream) errors; the request itself starts the head
  // download, so a short poll lets it succeed instead of silently falling back
  // to track 0 and only working on the user's SECOND click. Returns the track
  // list on success; throws once the attempts run out.
  const probeAudioTracksWithRetry = async (player, attempts = 20, delay = 1500) => {
    let lastError
    for (let attempt = 0; attempt < attempts; attempt += 1) {
      if (!isMounted.current) return []
      try {
        // eslint-disable-next-line no-await-in-loop
        const { data: probe } = await axios.get(gstreamerProbeUrl(hash, player.id))
        return audioTracksOf(probe)
      } catch (error) {
        lastError = error
        if (attempt === attempts - 1) break
        // eslint-disable-next-line no-await-in-loop
        await wait(delay)
      }
    }
    throw lastError
  }

  const resolveAudioTracks = async (player, anchor) => {
    const cached = audioTracksByFile[player.id]
    if (cached !== undefined) {
      showAudioTracks(player, cached, anchor)
      return
    }

    setIsResolvingAudio(true)
    try {
      const tracks = await probeAudioTracksWithRetry(player)
      if (!isMounted.current) return

      setAudioTracksByFile(current => ({ ...current, [player.id]: tracks }))
      showAudioTracks(player, tracks, anchor)
    } catch (_) {
      // Probe never became available (dead swarm / unsupported container): fall
      // back to playing with the server-picked default track.
      if (isMounted.current) setSelectedPlayer(playerWithAudio(player, -1))
    } finally {
      if (isMounted.current) setIsResolvingAudio(false)
    }
  }

  const selectAudioTrack = (track, ordinal) => {
    if (!audioMenuPlayer) return
    setAudioMenuAnchor(null)
    setSelectedPlayer(playerWithAudio(audioMenuPlayer, audioTrackNumber(track, ordinal)))
  }

  useEffect(() => {
    if (!openEpisodeMenuAfterResolve || players.length <= 1 || !episodeButtonRef.current) return
    setEpisodeMenuAnchor(episodeButtonRef.current)
    setOpenEpisodeMenuAfterResolve(false)
  }, [openEpisodeMenuAfterResolve, players.length])

  const markPlayerUnsupported = key => {
    setUnsupportedPlayers(current => ({ ...current, [key]: true }))
    setSelectedPlayer(current => (current?.key === key ? null : current))
  }
  const resolvePlayers = async () => {
    setIsResolvingPlayers(true)
    setPlayerResolveFailed(false)

    try {
      const files = await requestTorrentFiles(hash, () => isMounted.current)
      if (!isMounted.current) return

      const loadedPlayers = files.filter(({ path }) => isFilePlayable(path)).map(createPlayer)
      setResolvedFileList(files)
      if (!(playAction ? loadedPlayers.length : loadedPlayers.some(canPlayHere))) {
        setPlayerResolveFailed(true)
      } else if (loadedPlayers.length === 1) {
        if (playAction) {
          playInOther(loadedPlayers[0])
        } else if (loadedPlayers[0].hls) {
          await resolveAudioTracks(loadedPlayers[0])
        } else {
          setSelectedPlayer(loadedPlayers[0])
        }
      } else {
        setOpenEpisodeMenuAfterResolve(true)
      }
    } catch (_) {
      if (isMounted.current) setPlayerResolveFailed(true)
    } finally {
      if (isMounted.current) setIsResolvingPlayers(false)
    }
  }

  return (
    <>
      <TorrentCard>
        {onSelect && (
          <SelectButton
            type='button'
            role='checkbox'
            aria-checked={isSelected}
            aria-label={title || name}
            isSelected={isSelected}
            onClick={() => onSelect(hash)}
          >
            {isSelected ? <CheckBoxIcon /> : <CheckBoxOutlineBlankIcon />}
          </SelectButton>
        )}
        <TorrentCardPoster isPoster={poster} onClick={handleClickOpenEditDialog}>
          {poster ? <img src={poster} alt='poster' loading='lazy' decoding='async' /> : <NoImageIcon />}
          {resume && (
            <ResumeButton
              type='button'
              title={t('ContinueFrom', { time: shortTime(resume.position) })}
              aria-label={t('ContinueFrom', { time: shortTime(resume.position) })}
              onClick={goOn}
            >
              <PlayArrowIcon />
              {shortTime(resume.position)}
            </ResumeButton>
          )}
        </TorrentCardPoster>

        <TorrentCardButtons>
          <StyledButton onClick={openDetailedInfo}>
            <UnfoldMoreIcon />
            <span>{t('Details')}</span>
          </StyledButton>

          {isVlcUsed && showQuickVlcButton && singlePlayer && (
            <StyledButton onClick={openSingleFileInVlc} title={t('SettingsDialog.UseVLC')}>
              <PlayArrowIcon />
              <span>VLC</span>
            </StyledButton>
          )}

          {singlePlayer && availablePlayers.length ? (
            playAction ? (
              <StyledButton onClick={() => playInOther(singlePlayer)}>
                <PlayArrowIcon />
                <span>{t('Play')}</span>
              </StyledButton>
            ) : singlePlayer.hls ? (
              <StyledButton
                ref={audioButtonRef}
                disabled={isResolvingAudio || isResolvingPlayers}
                aria-haspopup='menu'
                aria-expanded={Boolean(audioMenuAnchor)}
                onClick={event => resolveAudioTracks(singlePlayer, event.currentTarget)}
              >
                {isResolvingAudio || isResolvingPlayers ? (
                  <CircularProgress size={20} color='inherit' />
                ) : (
                  <PlayArrowIcon />
                )}
                <span>{t('Play')}</span>
              </StyledButton>
            ) : (
              <VideoPlayer
                title={title}
                videoSrc={singlePlayer.videoSrc}
                downloadSrc={singlePlayer.downloadSrc}
                hash={hash}
                fileId={singlePlayer.id}
                heartbeatSrc={singlePlayer.heartbeatSrc}
                releaseSrc={singlePlayer.releaseSrc}
                onNotSupported={() => markPlayerUnsupported(singlePlayer.key)}
              />
            )
          ) : players.length > 1 && availablePlayers.length ? (
            <>
              <StyledButton
                ref={episodeButtonRef}
                disabled={isResolvingAudio}
                aria-haspopup='menu'
                aria-expanded={Boolean(episodeMenuAnchor)}
                onClick={event => setEpisodeMenuAnchor(event.currentTarget)}
              >
                {isResolvingAudio ? <CircularProgress size={20} color='inherit' /> : <PlayArrowIcon />}
                <span>{t('Play')}</span>
              </StyledButton>
              <Menu
                anchorEl={episodeMenuAnchor}
                open={Boolean(episodeMenuAnchor)}
                onClose={() => setEpisodeMenuAnchor(null)}
                getContentAnchorEl={null}
                anchorOrigin={{ vertical: 'bottom', horizontal: 'left' }}
                transformOrigin={{ vertical: 'top', horizontal: 'left' }}
                PaperProps={{ style: { maxHeight: '65vh', width: 420, maxWidth: 'calc(100vw - 32px)' } }}
              >
                {!currentHistory?.ids && (
                  <MenuItem disabled role='presentation' style={{ padding: '4px 16px' }}>
                    <div
                      role='status'
                      aria-label={`${t('Viewed')}: ${t(currentHistory?.failed ? 'Error' : 'Loading')}`}
                      style={{ display: 'flex' }}
                    >
                      {currentHistory?.failed ? <ErrorOutlineIcon fontSize='small' /> : <CircularProgress size={20} />}
                    </div>
                  </MenuItem>
                )}
                {availablePlayers.map(player => (
                  <MenuItem
                    key={player.key}
                    onClick={() => {
                      setEpisodeMenuAnchor(null)
                      // For a transcoded (hls) episode, probe its audio tracks and
                      // offer the picker just like a single-file movie does; a plain
                      // stream has no server-side track list, so play it directly.
                      if (playAction) playInOther(player)
                      else if (player.hls) resolveAudioTracks(player, episodeButtonRef.current)
                      else setSelectedPlayer(player)
                    }}
                  >
                    <ListItemIcon style={{ minWidth: 34 }}>
                      {currentHistory?.ids?.includes(player.id) ? (
                        <CheckIcon fontSize='small' role='img' aria-hidden={false} aria-label={t('Viewed')} />
                      ) : (
                        <PlayArrowIcon fontSize='small' />
                      )}
                    </ListItemIcon>
                    <ListItemText primary={player.label} secondary={humanizeSize(player.length)} />
                  </MenuItem>
                ))}
              </Menu>
            </>
          ) : (playAction || gstRuntime.built_in) && !playerResolveFailed && players.length === 0 ? (
            <StyledButton disabled={isResolvingPlayers} onClick={resolvePlayers}>
              {isResolvingPlayers ? <CircularProgress size={20} color='inherit' /> : <PlayArrowIcon />}
              <span>{t('Play')}</span>
            </StyledButton>
          ) : (
            <StyledButton
              onClick={() => {
                window.open(fullPlaylistLink, '_blank')
              }}
            >
              <PlayArrowIcon />
              <span>{t('Playlist')}</span>
            </StyledButton>
          )}

          {/* Shared audio-track picker — driven by audioMenuAnchor from either a
              single-file movie or a chosen episode, so it must live outside the
              play-button branches (which render only one of them at a time). */}
          <Menu
            anchorEl={audioMenuAnchor}
            open={Boolean(audioMenuAnchor)}
            onClose={() => setAudioMenuAnchor(null)}
            getContentAnchorEl={null}
            anchorOrigin={{ vertical: 'bottom', horizontal: 'left' }}
            transformOrigin={{ vertical: 'top', horizontal: 'left' }}
            PaperProps={{ style: { maxHeight: '65vh', width: 420, maxWidth: 'calc(100vw - 32px)' } }}
          >
            {audioMenuTracks.map((track, ordinal) => {
              const label = audioTrackLabel(track, ordinal, t)
              return (
                <MenuItem key={audioTrackNumber(track, ordinal)} onClick={() => selectAudioTrack(track, ordinal)}>
                  <ListItemIcon style={{ minWidth: 34 }}>
                    <AudiotrackIcon fontSize='small' />
                  </ListItemIcon>
                  <ListItemText primary={label.primary} secondary={label.secondary} />
                </MenuItem>
              )
            })}
          </Menu>

          {selectedPlayer && (
            <VideoPlayer
              key={selectedPlayer.key}
              title={selectedPlayer.playerTitle || selectedPlayer.label}
              videoSrc={selectedPlayer.videoSrc}
              downloadSrc={selectedPlayer.downloadSrc}
              hash={hash}
              fileId={selectedPlayer.id}
              hls={selectedPlayer.hls}
              audio={selectedPlayer.audio}
              heartbeatSrc={selectedPlayer.heartbeatSrc}
              releaseSrc={selectedPlayer.releaseSrc}
              initiallyOpen
              showTrigger={false}
              onClose={() => setSelectedPlayer(null)}
              onNotSupported={() => markPlayerUnsupported(selectedPlayer.key)}
            />
          )}

          <StyledButton onClick={() => dropTorrent(torrent)}>
            <CloseIcon />
            <span>{t('Drop')}</span>
          </StyledButton>

          <StyledButton onClick={openDeleteTorrentAlert}>
            <DeleteIcon />
            <span>{t('Delete')}</span>
          </StyledButton>
        </TorrentCardButtons>

        <TorrentCardDescription>
          <div className='description-title-wrapper'>
            <div className='description-section-name'>
              {category ? (catIndex >= 0 ? t(catArray.name) : category) : t('Name')}
            </div>
            <div className='description-torrent-title'>{parsedTitle}</div>
          </div>

          <div className='description-statistics-wrapper'>
            <div className='description-statistics-element-wrapper'>
              <div className='description-section-name'>
                <StatusIndicator stat={stat} />
                {t('Size')}
              </div>
              <div className='description-statistics-element-value'>{torrentSize > 0 && humanizeSize(torrentSize)}</div>
            </div>

            <div className='description-statistics-element-wrapper'>
              <div className='description-section-name'>{t('Speed')}</div>
              <div className='description-statistics-element-value'>
                {downloadSpeed > 0 ? humanizeSpeed(downloadSpeed) : '---'}
              </div>
            </div>

            <div className='description-statistics-element-wrapper'>
              <div className='description-section-name'>{t('Peers')}</div>
              <div className='description-statistics-element-value'>{getPeerString(torrent) || '---'}</div>
            </div>
          </div>
        </TorrentCardDescription>
      </TorrentCard>

      <StyledDialog
        open={isDetailedInfoOpened}
        onClose={closeDetailedInfo}
        fullScreen={fullScreen}
        fullWidth
        maxWidth='xl'
        TransitionComponent={Transition}
        ref={detailedInfoDialogRef}
      >
        <DialogTorrentDetailsContent closeDialog={closeDetailedInfo} torrent={torrent} />
      </StyledDialog>

      <Dialog open={isDeleteTorrentOpened} onClose={closeDeleteTorrentAlert}>
        <DialogTitle>{t('DeleteTorrent?')}</DialogTitle>
        <DialogActions>
          <Button variant='outlined' onClick={closeDeleteTorrentAlert} color='secondary'>
            {t('Cancel')}
          </Button>

          <Button
            variant='contained'
            onClick={() => {
              deleteTorrent(torrent)
              closeDeleteTorrentAlert()
            }}
            color='secondary'
            autoFocus
          >
            {t('OK')}
          </Button>
        </DialogActions>
      </Dialog>

      <Snackbar open={isCopied} autoHideDuration={1500} onClose={() => setIsCopied(false)} message={t('Copied')} />

      {isEditDialogOpen && (
        <AddDialog
          hash={hash}
          title={title}
          name={name}
          poster={poster}
          handleClose={handleCloseEditDialog}
          category={category}
        />
      )}
    </>
  )
}

export const StatusIndicator = ({ stat }) => {
  const { t } = useTranslation()

  const values = {
    [GETTING_INFO]: t('TorrentGettingInfo'),
    [PRELOAD]: t('TorrentPreload'),
    [WORKING]: t('TorrentWorking'),
    [CLOSED]: t('TorrentClosed'),
    [IN_DB]: t('TorrentInDb'),
  }

  const colors = {
    [GETTING_INFO]: '#2196F3',
    [PRELOAD]: '#FFC107',
    [WORKING]: '#CDDC39',
    [CLOSED]: '#E57373',
    [IN_DB]: '#9E9E9E',
  }

  return (
    <span className='description-status-wrapper'>
      <StatusIndicators color={colors[stat]} title={values[stat]} />
    </span>
  )
}

export default memo(Torrent, (prev, next) => {
  const p = prev.torrent
  const n = next.torrent
  return (
    p.hash === n.hash &&
    p.title === n.title &&
    p.name === n.name &&
    p.poster === n.poster &&
    p.category === n.category &&
    p.stat === n.stat &&
    p.torrent_size === n.torrent_size &&
    p.download_speed === n.download_speed &&
    p.data === n.data &&
    prev.isSelected === next.isSelected &&
    prev.onSelect === next.onSelect &&
    prev.resume?.file.id === next.resume?.file.id &&
    prev.resume?.position === next.resume?.position &&
    sameFileList(p.file_stats, n.file_stats)
  )
})

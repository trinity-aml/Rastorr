import {
  Box,
  Button,
  CircularProgress,
  DialogContent,
  DialogTitle,
  IconButton,
  ListItemText,
  Menu,
  MenuItem,
  Paper,
  Slider,
  Tooltip,
  Typography,
  useMediaQuery,
} from '@material-ui/core'
import { makeStyles, withStyles } from '@material-ui/core/styles'
import AudiotrackIcon from '@material-ui/icons/Audiotrack'
import CloseIcon from '@material-ui/icons/Close'
import CastIcon from '@material-ui/icons/Cast'
import CastConnectedIcon from '@material-ui/icons/CastConnected'
import Forward10Icon from '@material-ui/icons/Forward10'
import FullscreenIcon from '@material-ui/icons/Fullscreen'
import FullscreenExitIcon from '@material-ui/icons/FullscreenExit'
import GetAppIcon from '@material-ui/icons/GetApp'
import PauseIcon from '@material-ui/icons/Pause'
import PictureInPictureIcon from '@material-ui/icons/PictureInPicture'
import PlayArrowIcon from '@material-ui/icons/PlayArrow'
import Replay10Icon from '@material-ui/icons/Replay10'
import SpeedIcon from '@material-ui/icons/Speed'
import SubtitlesIcon from '@material-ui/icons/Subtitles'
import VolumeOffIcon from '@material-ui/icons/VolumeOff'
import VolumeUpIcon from '@material-ui/icons/VolumeUp'
import Hls from 'hls.js'
import { forwardRef, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { StyledDialog } from 'style/CustomMaterialUiStyles'
import { useTranslation } from 'react-i18next'
import { audioTrackLabel, audioTrackNumber } from 'utils/audioTracks'
import { canBrowserPlay } from 'utils/GoogleCast'
import { gstreamerMasterUrl } from 'utils/GStreamer'
import { useExternalMediaBase } from 'utils/MediaBase'
import { formatTime } from 'utils/time'
import { getPeerString, humanizeSize, humanizeSpeed } from 'utils/Utils'
import useAudioTracks from 'utils/useAudioTracks'
import useExternalSubtitles from 'utils/useExternalSubtitles'
import useGoogleCast from 'utils/useGoogleCast'
import usePlaybackPosition, { isNearEnd } from 'utils/usePlaybackPosition'
import useRelease from 'utils/useRelease'
import useSwarm from 'utils/useSwarm'
import { noteWatched, readWatchHistory } from 'utils/watchHistory'

import { StyledButton } from './TorrentCard/style'

const canPlayNativeHls = video =>
  Boolean(video.canPlayType('application/vnd.apple.mpegurl') || video.canPlayType('application/x-mpegURL'))

const PrettoSlider = withStyles(theme => ({
  root: {
    color: '#00a572',
    height: 6,
    [theme?.breakpoints?.down?.('sm')]: {
      height: 0,
    },
  },
  thumb: {
    height: 18,
    width: 18,
    backgroundColor: '#fff',
    border: '2px solid currentColor',
    marginTop: -6,
    marginLeft: -12,
    [theme?.breakpoints?.down?.('sm')]: {
      height: 15,
      width: 15,
      marginTop: -5,
      marginLeft: -7,
    },
  },
  track: {
    height: 6,
    borderRadius: 4,
    [theme?.breakpoints?.down?.('sm')]: {
      height: 5,
    },
  },
  rail: {
    height: 6,
    borderRadius: 4,
    [theme?.breakpoints?.down?.('sm')]: {
      height: 6,
    },
  },
}))(Slider)

const useStyles = makeStyles(theme => ({
  dialogPaper: {
    backgroundColor: '#fff',
    borderRadius: theme.spacing(1),
    // The desktop player floats as a modeless window: the modal root disables
    // pointer events so clicks fall through to the page behind, so the Paper
    // must re-enable them. A strong shadow makes it read as a window.
    pointerEvents: 'auto',
    boxShadow: theme.shadows[24],
  },
  // Desktop-only: the whole modal root ignores pointer events so clicks in the
  // empty area around the floating player fall through to the page behind; only
  // the Paper re-enables them (dialogPaper.pointerEvents = 'auto').
  modelessRoot: {
    pointerEvents: 'none',
  },
  header: {
    backgroundColor: '#00a572',
    color: '#fff',
    padding: theme.spacing(1, 2),
    display: 'flex',
    justifyContent: 'space-between',
    alignItems: 'center',
    userSelect: 'none',
  },
  videoWrapper: {
    position: 'relative',
    width: '100%',
    backgroundColor: '#000',
    overflow: 'hidden',
    '&:hover $controls, &:hover $centralControl, &:hover $skipButton, &:hover $swarm': {
      opacity: 1,
    },
  },
  video: {
    width: '100%',
    display: 'block',
    cursor: 'pointer',
    [theme.breakpoints.down('sm')]: {
      height: '94.5vh',
      width: '100vw',
      objectFit: 'contain',
    },
  },
  loadingOverlay: {
    position: 'absolute',
    top: 0,
    left: 0,
    width: '100%',
    height: '100%',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: 'rgba(0,0,0,0.6)',
    zIndex: 4,
  },
  swarm: {
    position: 'absolute',
    top: 0,
    left: 0,
    width: '100%',
    padding: theme.spacing(1, 2, 3, 2),
    background: 'linear-gradient(to bottom, rgba(0,0,0,0.8), transparent)',
    color: '#fff',
    textShadow: '0 0 3px #000, 0 0 3px #000',
    transition: 'opacity 200ms',
    opacity: 0,
    zIndex: 5,
    pointerEvents: 'none',
    [theme.breakpoints.down('sm')]: {
      opacity: 1,
    },
  },
  waiting: {
    position: 'absolute',
    top: '50%',
    left: '50%',
    transform: 'translate(-50%, -50%)',
    zIndex: 4,
    pointerEvents: 'none',
  },
  centralControl: {
    position: 'absolute',
    top: '50%',
    left: '50%',
    transform: 'translate(-50%, -50%)',
    borderRadius: '50%',
    padding: theme.spacing(1),
    backgroundColor: 'rgba(0,0,0,0.5)',
    opacity: 0,
    transition: 'opacity 200ms',
    zIndex: 3,
    color: '#fff',
    pointerEvents: 'none',
    animation: '$pulse 0.6s ease-out',
  },
  skipButton: {
    position: 'absolute',
    top: '50%',
    transform: 'translateY(-50%)',
    padding: theme.spacing(1),
    backgroundColor: 'rgba(0,0,0,0.4)',
    color: '#fff',
    opacity: 0,
    transition: 'opacity 200ms',
    zIndex: 3,
    '&:hover': { backgroundColor: 'rgba(0,0,0,0.6)' },
  },
  leftSkip: { left: theme.spacing(2) },
  rightSkip: { right: theme.spacing(2) },
  controls: {
    position: 'absolute',
    bottom: 0,
    left: 0,
    width: '100%',
    background: 'linear-gradient(to top, rgba(0,0,0,0.8), transparent)',
    padding: theme.spacing(0, 3, 2, 3),
    transition: 'opacity 200ms',
    opacity: 0,
    display: 'flex',
    flexDirection: 'column',
    gap: theme.spacing(0.5),
    zIndex: 3,
    pointerEvents: 'auto',
    [theme.breakpoints.down('sm')]: {
      opacity: 1,
      padding: theme.spacing(0, 1, 2, 1),
      gap: theme.spacing(0),
      background: 'linear-gradient(to top, rgba(0,0,0,0.95), transparent)',
    },
  },
  timeRow: {
    color: '#fff',
    paddingLeft: theme.spacing(2),
    [theme.breakpoints.down('sm')]: {
      paddingLeft: theme.spacing(1),
      fontSize: 9,
    },
  },
  slider: {
    color: '#00e68a',
    '& .MuiSlider-thumb': { backgroundColor: '#00e68a' },
    '& .MuiSlider-track': { borderRadius: 2 },
  },
  controlRow: {
    display: 'flex',
    alignItems: 'center',
  },
  iconButton: {
    color: '#fff',
    padding: 12,
    '&:hover': { backgroundColor: 'rgba(255,255,255,0.1)' },
    [theme.breakpoints.down('sm')]: {
      padding: 10,
    },
  },
  speedMenu: { minWidth: 100 },
  subtitleMenu: {
    '& .MuiPaper-root': {
      minWidth: 180,
      maxWidth: 320,
    },
  },
  '@keyframes pulse': {
    '0%': { transform: 'translate(-50%, -50%) scale(0.5)', opacity: 0 },
    '50%': { transform: 'translate(-50%, -50%) scale(1)', opacity: 1 },
    '100%': { transform: 'translate(-50%, -50%) scale(1.3)', opacity: 0 },
  },
}))

// The user does not want to see subtitle files until they are switched on again
const SUBTITLES_OFF = 'isSubtitlesOff'

const showTrack = element => {
  const track = element?.track
  if (track) track.mode = 'showing'
}

// The number of the sound track in the address of a playlist
const audioInAddress = address => Number(address?.match(/[?&]audio=(\d+)/)?.[1] ?? -1)

const swarmText = ({ torrent, filled, capacity }, t) =>
  [
    `↓ ${humanizeSpeed(torrent.download_speed) || `0 ${t('bps')}`}`,
    `${t('Peers')}: ${getPeerString(torrent) || 0}`,
    capacity > 0 && `${t('Cache')}: ${humanizeSize(filled) || `0 ${t('B')}`} / ${humanizeSize(capacity)}`,
  ]
    .filter(Boolean)
    .join('  ·  ')

const subtitleLabel = track => {
  const name = track.name || track.lang || 'Subtitle'
  return track.lang && track.lang.toLowerCase() !== name.toLowerCase() ? `${name} (${track.lang})` : name
}

// DraggablePaper lets the player window be repositioned by dragging its header
// (the MUI DialogTitle). It starts a drag only from the title bar — never from
// its buttons or the video area — and clamps the window so it can't be lost
// off-screen. `dragDisabled` turns it off (the fullscreen mobile layout). The
// MUI-provided ref is forwarded so the Dialog open/close transition keeps
// working; a second local ref measures the window for clamping.
const DraggablePaper = forwardRef(({ dragDisabled, style, ...paperProps }, ref) => {
  const [pos, setPos] = useState({ x: 0, y: 0 })
  const nodeRef = useRef(null)
  const dragRef = useRef(null)

  const setRefs = node => {
    nodeRef.current = node
    if (typeof ref === 'function') ref(node)
    // eslint-disable-next-line no-param-reassign
    else if (ref) ref.current = node
  }

  useEffect(() => {
    const onMove = e => {
      const d = dragRef.current
      if (!d) return
      const margin = 80
      const minX = margin - (d.baseX + d.width)
      const maxX = window.innerWidth - margin - d.baseX
      const minY = -d.baseY
      const maxY = window.innerHeight - margin - d.baseY
      const x = Math.max(minX, Math.min(maxX, d.ox + (e.clientX - d.sx)))
      const y = Math.max(minY, Math.min(maxY, d.oy + (e.clientY - d.sy)))
      setPos({ x, y })
    }
    const onUp = () => {
      dragRef.current = null
      document.body.style.userSelect = ''
    }
    document.addEventListener('mousemove', onMove)
    document.addEventListener('mouseup', onUp)
    return () => {
      document.removeEventListener('mousemove', onMove)
      document.removeEventListener('mouseup', onUp)
    }
  }, [])

  const onMouseDown = e => {
    if (dragDisabled || e.button !== 0) return
    if (!e.target.closest('.MuiDialogTitle-root') || e.target.closest('button')) return
    const rect = nodeRef.current ? nodeRef.current.getBoundingClientRect() : null
    dragRef.current = {
      sx: e.clientX,
      sy: e.clientY,
      ox: pos.x,
      oy: pos.y,
      width: rect ? rect.width : 0,
      baseX: rect ? rect.left - pos.x : 0,
      baseY: rect ? rect.top - pos.y : 0,
    }
    document.body.style.userSelect = 'none'
  }

  return (
    <Paper
      {...paperProps}
      ref={setRefs}
      onMouseDown={onMouseDown}
      style={{ ...style, transform: dragDisabled ? undefined : `translate(${pos.x}px, ${pos.y}px)` }}
    />
  )
})

const VideoPlayer = ({
  videoSrc,
  downloadSrc = videoSrc,
  // which file of which torrent it is
  hash,
  fileId,
  title,
  onNotSupported,
  hls = false,
  // the sound track that was chosen for this file, -1 if there was no choice
  audio,
  heartbeatSrc = '',
  releaseSrc = '',
  showTrigger = true,
  initiallyOpen = false,
  onClose,
}) => {
  const classes = useStyles()
  const isMobile = useMediaQuery('@media (max-width:930px)')
  const videoRef = useRef(null)
  const hlsRef = useRef(null)
  const onNotSupportedRef = useRef(onNotSupported)
  // True while the pointer is over the floating player; gates keyboard shortcuts
  // so the modeless player doesn't hijack Space/Arrows from the page behind.
  const pointerInsideRef = useRef(false)
  const { t, i18n } = useTranslation()
  const [open, setOpen] = useState(initiallyOpen)
  const [videoElement, setVideoElement] = useState(null)
  const [loading, setLoading] = useState(true)
  const [isWaiting, setIsWaiting] = useState(false)
  const [isFailed, setIsFailed] = useState(false)
  const [playing, setPlaying] = useState(false)
  const [currentTime, setCurrentTime] = useState(0)
  const [duration, setDuration] = useState(0)
  const [muted, setMuted] = useState(false)
  const [volume, setVolume] = useState(1)
  const [fullscreen, setFullscreen] = useState(false)
  const [anchorEl, setAnchorEl] = useState(null)
  const [speed, setSpeed] = useState(1)
  const [subtitleAnchorEl, setSubtitleAnchorEl] = useState(null)
  const [subtitleTracks, setSubtitleTracks] = useState([])
  const [subtitleTrack, setSubtitleTrack] = useState(-1)
  const [audioAnchorEl, setAudioAnchorEl] = useState(null)
  // The sound that was chosen while the film was playing, and where: `{ audio, time }`
  const [switched, setSwitched] = useState(null)
  const keptSubtitleTrackRef = useRef(-1)
  const usualAudio = useMemo(
    () => (hls && open && audio === undefined ? readWatchHistory()[hash]?.audio : audio) ?? -1,
    [audio, hash, hls, open],
  )
  const wantedAudio = switched?.audio ?? usualAudio
  const source = hls && hash && wantedAudio >= 0 ? gstreamerMasterUrl(hash, fileId, wantedAudio) : videoSrc
  const audioTracks = useAudioTracks(hash, fileId, open && hls && !loading)
  // the server says which one it has taken itself
  const [servedAudio, setServedAudio] = useState(-1)
  const presentAudio = wantedAudio >= 0 ? wantedAudio : servedAudio
  const swarm = useSwarm(hash, open)
  const mediaBase = useExternalMediaBase()
  const cast = useGoogleCast({ active: open, source, base: mediaBase, hls, title, video: videoElement })
  const displayTime = cast.connected ? cast.currentTime : currentTime
  const displayDuration = cast.connected ? cast.duration : duration
  const displayPlaying = cast.connected ? !cast.paused : playing
  const castLabel = cast.connected
    ? 'Disconnect'
    : cast.busy
    ? 'Connecting'
    : cast.error || (!cast.ready ? 'Loading' : !cast.available ? 'NoDevices' : 'Start')

  // Set once the film is where it has to start: what it shows before is not a position to remember
  const hasStartedRef = useRef(false)
  const start = usePlaybackPosition({
    hash,
    fileId,
    isOpen: open,
    isPlaying: displayPlaying,
    getTime: () => (hasStartedRef.current ? displayTime : NaN),
    getDuration: () => displayDuration,
  })

  // With another sound the film goes on from where it is
  const begin = switched && start !== undefined ? switched.time : start

  useEffect(() => {
    if (!open || !hash || fileId === undefined) return undefined
    noteWatched(hash, fileId, audio >= 0 ? audio : undefined)
    return () => setSwitched(null)
  }, [open, hash, fileId, audio])

  // With GStreamer they are in the playlist
  const externalSubtitles = useExternalSubtitles(hash, fileId, open && !hls)
  const subtitles = hls ? subtitleTracks : externalSubtitles
  const shownSubtitles = externalSubtitles[subtitleTrack]
  const language = i18n?.language

  const setVideoNode = useCallback(node => {
    const previous = videoRef.current
    if (!node && previous) {
      // the browser would go on loading the file until it cleans up
      previous.pause()
      previous.removeAttribute('src')
      previous.load()
    }
    videoRef.current = node
    setVideoElement(node)
  }, [])

  useEffect(() => {
    onNotSupportedRef.current = onNotSupported
  }, [onNotSupported])

  useEffect(() => {
    const supported = hls
      ? Hls.isSupported() || canPlayNativeHls(document.createElement('video'))
      : canBrowserPlay(videoSrc)
    if (!supported) onNotSupportedRef.current?.()
  }, [hls, videoSrc])

  const goToStart = useCallback(() => {
    const video = videoRef.current
    if (hasStartedRef.current || begin === undefined || !(video?.readyState >= HTMLMediaElement.HAVE_METADATA)) return
    hasStartedRef.current = true
    if (!begin) return
    video.currentTime = isNearEnd(begin, video.duration) ? 0 : begin
    setCurrentTime(video.currentTime)
  }, [begin])

  useEffect(() => {
    hasStartedRef.current = false
    setIsFailed(false)
    setIsWaiting(false)
  }, [open, hash, fileId, source])

  // After casting the film goes on here from where it was on the TV
  const castTimeRef = useRef(0)
  useEffect(() => {
    if (cast.connected) {
      castTimeRef.current = cast.currentTime || castTimeRef.current
      return
    }
    if (castTimeRef.current && videoRef.current) {
      videoRef.current.currentTime = castTimeRef.current
      setCurrentTime(castTimeRef.current)
    }
    castTimeRef.current = 0
  }, [cast.connected, cast.currentTime])

  // the length of the film may be known before
  useEffect(goToStart, [goToStart])

  useEffect(() => {
    if (!externalSubtitles.length) return
    const own = externalSubtitles.findIndex(({ lang }) => lang && lang === language)
    setSubtitleTrack(localStorage.getItem(SUBTITLES_OFF) ? -1 : Math.max(own, 0))
  }, [externalSubtitles, language])

  useEffect(() => {
    if (!open || !hls || !videoElement || begin === undefined) return undefined

    const video = videoElement

    let hlsPlayer
    let nativeHls = false
    setLoading(true)
    setSubtitleTracks([])
    setSubtitleTrack(-1)

    if (Hls.isSupported()) {
      hlsPlayer = new Hls({
        // -1 is the beginning; the film is converted from there on
        startPosition: begin || -1,
        // A GStreamer seek must flush the pipeline, refetch torrent data at the
        // new offset and transcode before the first byte of the segment is
        // ready — on a cold or slow swarm that easily exceeds hls.js's default
        // fragLoadPolicy.maxTimeToFirstByteMs (10s), which aborts the fetch and
        // retries, re-triggering the seek and stalling playback. Give slow
        // segments the same ~30s the server allows its pipeline to warm up.
        fragLoadPolicy: {
          default: {
            maxTimeToFirstByteMs: 30000,
            maxLoadTimeMs: 120000,
            timeoutRetry: { maxNumRetry: 4, retryDelayMs: 0, maxRetryDelayMs: 0 },
            errorRetry: { maxNumRetry: 6, retryDelayMs: 1000, maxRetryDelayMs: 8000 },
          },
        },
      })
      hlsRef.current = hlsPlayer
      // A cold GStreamer pipeline answers /gst/.../master.m3u8 with 502 until
      // the file head is buffered (server-side state-change timeout). This hits
      // an episode inside a multi-file torrent hardest — its head sits at a
      // file offset that libtorrent only fetches once playback is requested. A
      // manifest-level failure has no level to resume, so startLoad() can't
      // recover and the player would hang forever. Re-fetch the manifest for up
      // to ~30s (matching the server's pipeline-ready window) until it warms up.
      let manifestRetries = 0
      const maxManifestRetries = 15
      hlsPlayer.on(Hls.Events.MANIFEST_PARSED, (_, data) => {
        manifestRetries = 0
        setSubtitleTracks(data.subtitleTracks || [])
        setSubtitleTrack(hlsPlayer.subtitleTrack)
        setServedAudio(audioInAddress(data.levels?.[0]?.url?.[0]))
        video.play().catch(() => {})
      })
      hlsPlayer.on(Hls.Events.SUBTITLE_TRACKS_UPDATED, (_, data) => {
        setSubtitleTracks(data.subtitleTracks || [])
        // they stay as they were with the other sound
        const kept = keptSubtitleTrackRef.current
        if (kept < 0 || kept >= (data.subtitleTracks || []).length) return
        keptSubtitleTrackRef.current = -1
        hlsPlayer.subtitleDisplay = true
        hlsPlayer.subtitleTrack = kept
      })
      hlsPlayer.on(Hls.Events.SUBTITLE_TRACK_SWITCH, (_, data) => {
        setSubtitleTrack(data.id)
      })
      hlsPlayer.on(Hls.Events.ERROR, (_, data) => {
        if (!data.fatal) return

        if (data.type === Hls.ErrorTypes.NETWORK_ERROR) {
          // manifestLoadError / manifestLoadTimeOut / manifestParsingError etc.
          const isManifest = typeof data.details === 'string' && data.details.indexOf('manifest') === 0
          if (isManifest) {
            if (manifestRetries < maxManifestRetries) {
              manifestRetries += 1
              window.setTimeout(() => {
                if (hlsRef.current === hlsPlayer) hlsPlayer.loadSource(source)
              }, 2000)
            } else {
              hlsPlayer.stopLoad()
              setLoading(false)
              setIsFailed(true)
            }
          } else {
            hlsPlayer.startLoad()
          }
        } else if (data.type === Hls.ErrorTypes.MEDIA_ERROR) {
          hlsPlayer.recoverMediaError()
        } else {
          hlsPlayer.stopLoad()
          setLoading(false)
          setIsFailed(true)
        }
      })
      hlsPlayer.loadSource(source)
      hlsPlayer.attachMedia(video)
    } else if (canPlayNativeHls(video)) {
      nativeHls = true
      video.src = source
      video.load()
      video.play().catch(() => {})
    } else {
      onNotSupportedRef.current?.()
    }

    return () => {
      if (hlsRef.current === hlsPlayer) hlsRef.current = null
      if (hlsPlayer) hlsPlayer.destroy()
      setSubtitleAnchorEl(null)
      setAudioAnchorEl(null)
      setSubtitleTracks([])
      setSubtitleTrack(-1)
      if (nativeHls) {
        video.pause()
        video.removeAttribute('src')
        video.load()
      }
    }
  }, [hls, open, begin, videoElement, source])

  useEffect(() => {
    if (!open || !heartbeatSrc) return undefined

    const timer = window.setInterval(() => {
      fetch(heartbeatSrc, { cache: 'no-store' }).catch(() => {})
    }, 10 * 1000)

    return () => window.clearInterval(timer)
  }, [heartbeatSrc, open])

  useRelease(releaseSrc, open, cast.connected || cast.busy)

  const handlePlayPause = useCallback(() => {
    if (cast.connected) {
      cast.toggle()
      return
    }
    const video = videoRef.current
    if (!video) return
    video.paused ? video.play() : video.pause()
  }, [cast])

  const handleTimeUpdate = () => setCurrentTime(videoRef.current.currentTime)
  const handleLoaded = () => {
    setDuration(videoRef.current.duration)
    // another source sets it back
    videoRef.current.playbackRate = speed
    setLoading(false)
    goToStart()
  }
  const handleSeek = (_, val) => {
    if (cast.connected) {
      cast.seek(val)
      return
    }
    videoRef.current.currentTime = val
    handleTimeUpdate()
  }
  const handleVolume = (_, val) => {
    const v = val / 100
    videoRef.current.volume = v
    setVolume(v)
    setMuted(v === 0)
  }
  const toggleMute = () => {
    videoRef.current.muted = !muted
    setMuted(m => !m)
  }

  const skip = useCallback(
    secs => {
      if (cast.connected) {
        cast.seek(cast.currentTime + secs)
        return
      }
      const video = videoRef.current
      if (!video) return
      const target = Math.min(Math.max(video.currentTime + secs, 0), duration)
      video.currentTime = target
      setCurrentTime(target)
    },
    [cast, duration],
  )

  const enterFull = () => videoRef.current.requestFullscreen()
  const exitFull = () => document.exitFullscreen()

  useEffect(() => {
    const onFull = () => setFullscreen(!!document.fullscreenElement)
    document.addEventListener('fullscreenchange', onFull)
    return () => document.removeEventListener('fullscreenchange', onFull)
  }, [])

  const openSpeedMenu = e => setAnchorEl(e.currentTarget)
  const closeSpeedMenu = () => setAnchorEl(null)
  const changeSpeed = val => {
    videoRef.current.playbackRate = val
    setSpeed(val)
    closeSpeedMenu()
  }
  const openSubtitleMenu = e => setSubtitleAnchorEl(e.currentTarget)
  const closeSubtitleMenu = () => setSubtitleAnchorEl(null)
  const changeSubtitleTrack = index => {
    const hlsPlayer = hlsRef.current
    if (hlsPlayer) {
      hlsPlayer.subtitleDisplay = index >= 0
      hlsPlayer.subtitleTrack = index
    } else if (index >= 0) {
      localStorage.removeItem(SUBTITLES_OFF)
    } else {
      localStorage.setItem(SUBTITLES_OFF, 'true')
    }
    setSubtitleTrack(index)
    closeSubtitleMenu()
  }
  const changeAudio = number => {
    setAudioAnchorEl(null)
    if (number === presentAudio) return
    keptSubtitleTrackRef.current = subtitleTrack
    noteWatched(hash, fileId, number)
    setSwitched({ audio: number, time: videoRef.current.currentTime })
  }
  const downloadVideo = () => {
    const a = document.createElement('a')
    a.href = downloadSrc
    a.download = ''
    document.body.appendChild(a)
    a.click()
    document.body.removeChild(a)
  }

  const closePlayer = () => {
    setOpen(false)
    onClose?.()
  }

  // Ignore backdrop clicks so a stray click outside the window doesn't kill
  // playback; Escape and the Close button still close it.
  const handleDialogClose = (_event, reason) => {
    if (reason === 'backdropClick') return
    closePlayer()
  }

  const handleKey = useCallback(
    e => {
      if (!open) return
      // Modeless on desktop: only act while the pointer is over the player, so
      // Space/Arrows don't hijack typing or scrolling on the page behind.
      if (!isMobile && !pointerInsideRef.current) return
      switch (e.key) {
        case ' ':
          e.preventDefault()
          handlePlayPause()
          break
        case 'ArrowRight':
          e.preventDefault()
          skip(10)
          break
        case 'ArrowLeft':
          e.preventDefault()
          skip(-10)
          break
        default:
          break
      }
    },
    [open, isMobile, handlePlayPause, skip],
  )
  useEffect(() => {
    document.addEventListener('keydown', handleKey)
    return () => document.removeEventListener('keydown', handleKey)
  }, [handleKey])

  return (
    <>
      {showTrigger && (
        <StyledButton
          onClick={() => {
            setLoading(true)
            setOpen(true)
          }}
        >
          <PlayArrowIcon />
          <span>{t('Play')}</span>
        </StyledButton>
      )}
      <StyledDialog
        open={open}
        onClose={handleDialogClose}
        maxWidth='lg'
        fullWidth
        fullScreen={isMobile}
        hideBackdrop={!isMobile}
        disableEnforceFocus={!isMobile}
        disableAutoFocus={!isMobile}
        disableScrollLock={!isMobile}
        classes={isMobile ? { paper: classes.dialogPaper } : { root: classes.modelessRoot, paper: classes.dialogPaper }}
        PaperComponent={DraggablePaper}
        PaperProps={{
          dragDisabled: isMobile,
          onMouseEnter: () => {
            pointerInsideRef.current = true
          },
          onMouseLeave: () => {
            pointerInsideRef.current = false
          },
        }}
      >
        <DialogTitle className={classes.header} disableTypography style={{ cursor: isMobile ? 'default' : 'move' }}>
          <Typography variant='h6' noWrap>
            {title || 'Video Player'}
          </Typography>
          <IconButton size='medium' onClick={closePlayer} className={classes.iconButton} aria-label={t('Close')}>
            <CloseIcon fontSize='medium' />
          </IconButton>
        </DialogTitle>
        <DialogContent style={{ padding: 0 }}>
          {cast.error && (
            <Box role='status' p={1} bgcolor='#222' color='#fff'>
              <Typography variant='body2'>{t(`GoogleCast.${cast.error}`)}</Typography>
            </Box>
          )}
          <Box className={classes.videoWrapper} onClick={handlePlayPause} style={isMobile ? { minHeight: 240 } : {}}>
            {/* eslint-disable-next-line jsx-a11y/media-has-caption */}
            <video
              autoPlay
              ref={setVideoNode}
              src={hls ? undefined : source}
              onTimeUpdate={handleTimeUpdate}
              onLoadedMetadata={handleLoaded}
              onPlay={() => setPlaying(true)}
              onPause={() => setPlaying(false)}
              onWaiting={() => setIsWaiting(true)}
              onPlaying={() => setIsWaiting(false)}
              onCanPlay={() => setIsWaiting(false)}
              onError={() => {
                // hls.js deals with its own errors
                if (hlsRef.current) return
                setLoading(false)
                setIsFailed(true)
              }}
              className={classes.video}
            >
              {/* only this one: browsers may show another in their own language as well */}
              {shownSubtitles && (
                <track
                  key={shownSubtitles.src}
                  ref={showTrack}
                  kind='captions'
                  srcLang={shownSubtitles.lang || undefined}
                  label={shownSubtitles.name}
                  src={shownSubtitles.src}
                  default
                />
              )}
            </video>
            {swarm && !cast.connected && (
              <Typography
                variant='body2'
                noWrap
                className={classes.swarm}
                style={loading || isWaiting || isFailed ? { opacity: 1 } : undefined}
              >
                {swarmText(swarm, t)}
              </Typography>
            )}
            {isFailed && !cast.connected && (
              <Box className={classes.loadingOverlay} role='alert' onClick={event => event.stopPropagation()}>
                <Box textAlign='center' color='#fff'>
                  <Typography gutterBottom>{t('PlaybackFailed')}</Typography>
                  <Button href={downloadSrc} target='_blank' rel='noreferrer' variant='outlined' color='inherit'>
                    {t('OpenLink')}
                  </Button>
                </Box>
              </Box>
            )}
            {isWaiting && !loading && !isFailed && !cast.connected && (
              <Box className={classes.waiting}>
                <CircularProgress />
              </Box>
            )}
            {loading && !cast.connected && (
              <Box className={classes.loadingOverlay}>
                <CircularProgress fontSize='medium' />
              </Box>
            )}
            <IconButton
              size='medium'
              className={classes.centralControl}
              style={{
                opacity: displayPlaying || isWaiting || isFailed ? 0 : 1,
              }}
            >
              <PlayArrowIcon fontSize='medium' />
            </IconButton>
            <Box className={classes.controls} onClick={e => e.stopPropagation()}>
              {isMobile && (
                <Box className={classes.timeRow}>
                  <Typography variant='body2'>
                    {formatTime(displayTime)} / {formatTime(displayDuration)}
                  </Typography>
                </Box>
              )}
              <PrettoSlider
                className={classes.slider}
                value={Math.min(displayTime, displayDuration)}
                max={displayDuration}
                disabled={cast.connected && !cast.canSeek}
                onChange={handleSeek}
                size='medium'
              />
              <Box className={classes.controlRow}>
                <Tooltip title={displayPlaying ? t('Pause') : t('Play')}>
                  <IconButton
                    size='medium'
                    onClick={handlePlayPause}
                    className={classes.iconButton}
                    aria-label={displayPlaying ? t('Pause') : t('Play')}
                    disabled={cast.connected && !cast.canPause}
                  >
                    {displayPlaying ? <PauseIcon fontSize='medium' /> : <PlayArrowIcon fontSize='medium' />}
                  </IconButton>
                </Tooltip>
                <Tooltip title={t('Rewind-10-Sec')}>
                  <IconButton
                    size='medium'
                    className={classes.iconButton}
                    onClick={e => {
                      e.stopPropagation()
                      skip(-10)
                    }}
                  >
                    <Replay10Icon fontSize='medium' />
                  </IconButton>
                </Tooltip>

                <Tooltip title={t('Forward-10-Sec')}>
                  <IconButton
                    size='medium'
                    className={classes.iconButton}
                    onClick={e => {
                      e.stopPropagation()
                      skip(10)
                    }}
                  >
                    <Forward10Icon fontSize='medium' />
                  </IconButton>
                </Tooltip>
                <Tooltip title={muted ? t('Unmute') : t('Mute')}>
                  <IconButton
                    size='medium'
                    className={classes.iconButton}
                    onClick={toggleMute}
                    disabled={cast.connected}
                  >
                    {muted ? <VolumeOffIcon fontSize='medium' /> : <VolumeUpIcon fontSize='medium' />}
                  </IconButton>
                </Tooltip>
                {!isMobile && (
                  <Slider
                    className={classes.slider}
                    value={volume * 100}
                    disabled={cast.connected}
                    onChange={handleVolume}
                    size='medium'
                    style={{ width: 70 }}
                  />
                )}
                {!isMobile && (
                  <Box className={classes.timeRow}>
                    <Typography variant='body2'>
                      {formatTime(displayTime)} / {formatTime(displayDuration)}
                    </Typography>
                  </Box>
                )}
                <Box flexGrow={1} />
                <Tooltip title={t(`GoogleCast.${castLabel}`)}>
                  <span>
                    <IconButton
                      size='medium'
                      className={classes.iconButton}
                      aria-label={t(`GoogleCast.${cast.connected ? 'Disconnect' : 'Start'}`)}
                      disabled={!cast.connected && (!cast.available || cast.busy)}
                      onClick={cast.connected ? cast.disconnect : cast.start}
                    >
                      {cast.connected ? <CastConnectedIcon /> : <CastIcon />}
                    </IconButton>
                  </span>
                </Tooltip>
                {audioTracks.length > 1 && (
                  <>
                    <Tooltip title={t('GStreamer.AudioTrack')}>
                      <span>
                        <IconButton
                          size='medium'
                          onClick={event => setAudioAnchorEl(event.currentTarget)}
                          disabled={cast.connected}
                          className={classes.iconButton}
                          aria-label={t('GStreamer.AudioTrack')}
                          aria-haspopup='menu'
                        >
                          <AudiotrackIcon fontSize='medium' />
                        </IconButton>
                      </span>
                    </Tooltip>
                    <Menu anchorEl={audioAnchorEl} open={Boolean(audioAnchorEl)} onClose={() => setAudioAnchorEl(null)}>
                      {audioTracks.map((track, ordinal) => {
                        const number = audioTrackNumber(track, ordinal)
                        const label = audioTrackLabel(track, ordinal, t)
                        return (
                          <MenuItem key={number} selected={number === presentAudio} onClick={() => changeAudio(number)}>
                            <ListItemText primary={label.primary} secondary={label.secondary} />
                          </MenuItem>
                        )
                      })}
                    </Menu>
                  </>
                )}
                {subtitles.length > 0 && (
                  <>
                    <Tooltip title={t('GStreamer.Subtitles')}>
                      <IconButton
                        size='medium'
                        onClick={openSubtitleMenu}
                        disabled={cast.connected}
                        className={classes.iconButton}
                        style={subtitleTrack >= 0 ? { color: '#00e68a' } : undefined}
                      >
                        <SubtitlesIcon fontSize='medium' />
                      </IconButton>
                    </Tooltip>
                    <Menu
                      anchorEl={subtitleAnchorEl}
                      open={Boolean(subtitleAnchorEl)}
                      onClose={closeSubtitleMenu}
                      className={classes.subtitleMenu}
                    >
                      <MenuItem selected={subtitleTrack === -1} onClick={() => changeSubtitleTrack(-1)}>
                        {t('None')}
                      </MenuItem>
                      {subtitles.map((track, index) => (
                        <MenuItem
                          key={`${track.groupId || track.src || 'subs'}:${track.id ?? index}`}
                          selected={subtitleTrack === index}
                          onClick={() => changeSubtitleTrack(index)}
                        >
                          {subtitleLabel(track)}
                        </MenuItem>
                      ))}
                    </Menu>
                  </>
                )}
                <Tooltip title={t('Speed')}>
                  <IconButton
                    size='medium'
                    onClick={openSpeedMenu}
                    className={classes.iconButton}
                    disabled={cast.connected}
                  >
                    <SpeedIcon fontSize='medium' />
                  </IconButton>
                </Tooltip>
                <Menu
                  anchorEl={anchorEl}
                  open={Boolean(anchorEl)}
                  onClose={closeSpeedMenu}
                  className={classes.speedMenu}
                >
                  {[0.5, 1, 1.5, 2].map(r => (
                    <MenuItem key={r} selected={r === speed} onClick={() => changeSpeed(r)}>
                      {r}x
                    </MenuItem>
                  ))}
                </Menu>
                <Tooltip title={t('PIP')}>
                  <IconButton
                    size='medium'
                    className={classes.iconButton}
                    onClick={() => videoRef.current.requestPictureInPicture()}
                    disabled={cast.connected}
                  >
                    <PictureInPictureIcon fontSize='medium' />
                  </IconButton>
                </Tooltip>

                <Tooltip title={t('Download')}>
                  <IconButton size='medium' className={classes.iconButton} onClick={downloadVideo}>
                    <GetAppIcon fontSize='medium' />
                  </IconButton>
                </Tooltip>

                <Tooltip title={fullscreen ? t('ExitFullscreen') : t('Fullscreen')}>
                  <IconButton size='medium' onClick={fullscreen ? exitFull : enterFull} className={classes.iconButton}>
                    {fullscreen ? <FullscreenExitIcon fontSize='medium' /> : <FullscreenIcon fontSize='medium' />}
                  </IconButton>
                </Tooltip>
              </Box>
            </Box>
          </Box>
        </DialogContent>
      </StyledDialog>
    </>
  )
}

export default VideoPlayer

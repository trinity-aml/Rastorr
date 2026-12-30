import { useQuery } from '@tanstack/react-query'
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
} from 'react'
import { useTranslation } from 'react-i18next'

import { get } from '~/lib/api'
import { audioTrackLabel, audioTrackNumber, audioTracksOf } from '~/lib/audioTracks'
import { useBitRate } from '~/lib/bitRate'
import { bufferAhead } from '~/lib/bufferAhead'
import { canPlayHere, playableFiles, sourceOf } from '~/lib/files'
import { formatPeers, formatSize, formatSpeed, shortTime } from '~/lib/format'
import { gstProbe, useGstRuntime } from '~/lib/gstreamer'
import { useMediaBase } from '~/lib/mediaBase'
import { isNearEnd, usePlaybackPosition } from '~/lib/playbackPosition'
import { useRelease } from '~/lib/release'
import { useStored } from '~/lib/stored'
import { useSubtitleFiles } from '~/lib/subtitles'
import { useCache } from '~/lib/swarm'
import { describeTitle, episodeCode, episodeLabel } from '~/lib/titles'
import type { CacheState, Translate } from '~/lib/types'
import { noteDuration, noteWatched, readWatchHistory } from '~/lib/watchHistory'
import { playing, type Playing } from '~/features/play/play'
import { Icon, type IconName } from '~/ui/Icon'
import { Menu } from '~/ui/Menu'
import { Round } from '~/ui/parts'
import { useCast } from './useCast'
import { useHls } from './useHls'
import { Window } from './Window'
import './player.css'

const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2]
const SKIP = 10
// Milliseconds
const HIDE_AFTER = 3000
const SEEK_AFTER = 250
const HEARTBEAT = 10_000

// Keys of keyboards and of remote controls; TVs often tell only a number
const KEYS: Record<string, string> = {
  ' ': 'toggle',
  k: 'toggle',
  MediaPlayPause: 'toggle',
  MediaPlay: 'toggle',
  MediaPause: 'toggle',
  ArrowLeft: 'back',
  MediaRewind: 'back',
  ArrowRight: 'forward',
  MediaFastForward: 'forward',
  f: 'fullscreen',
  m: 'mute',
  Escape: 'close',
  MediaStop: 'close',
}
const NUMBERS: Record<number, string> = {
  415: 'toggle',
  19: 'toggle',
  10252: 'toggle',
  412: 'back',
  417: 'forward',
  413: 'close',
}

const swarmText = (cache: CacheState, bitRate: number, t: Translate) => {
  const { Torrent: torrent, Filled: filled = 0, Capacity: capacity = 0 } = cache
  if (!torrent) return ''
  const ahead = bufferAhead(cache, bitRate)
  return [
    `↓ ${formatSpeed(torrent.download_speed)}`,
    `${t('Peers')}: ${formatPeers(torrent) || 0}`,
    ahead?.seconds
      ? `${t('BufferAhead')}: ${shortTime(ahead.seconds)}`
      : capacity > 0 && `${t('Cache')}: ${formatSize(filled)} / ${formatSize(capacity)}`,
  ]
    .filter(Boolean)
    .join('  ·  ')
}

const subtitleName = ({ name, lang }: { name?: string; lang?: string }) => {
  const text = name || lang || '—'
  return lang && lang.toLowerCase() !== text.toLowerCase() ? `${text} (${lang})` : text
}

const showTrack = (element: HTMLTrackElement | null) => {
  if (element?.track) element.track.mode = 'showing'
}

const canBeSmall = () => window.matchMedia('(min-width: 761px)').matches

export const Player = ({ film, onClose }: { film: Playing; onClose: () => void }) => {
  const { torrent, file } = film
  const { hash } = torrent
  const { t, i18n } = useTranslation()
  const runtime = useGstRuntime()
  const mediaBase = useMediaBase()

  // The sound that was chosen while the film was playing, and where it was then
  const [switched, setSwitched] = useState<{ audio: number; time: number }>()
  const [usualAudio] = useState(() => film.audio ?? readWatchHistory()[hash]?.audio ?? -1)
  const wantedAudio = switched?.audio ?? usualAudio
  // GStreamer does not know the film, but the browser may
  const [isRefused, setIsRefused] = useState(false)
  const converter = isRefused ? { built_in: false } : runtime
  const { video: source, file: link, hls, heartbeat, release } = sourceOf(hash, file, converter, wantedAudio)

  const [video, setVideo] = useState<HTMLVideoElement | null>(null)
  // the address that has got so far
  const [loadedSource, setLoadedSource] = useState('')
  const [failedSource, setFailedSource] = useState('')
  // the address that was played to the end
  const [endedSource, setEndedSource] = useState('')
  const isLoading = loadedSource !== source
  const isFailed = failedSource === source
  const [isWaiting, setIsWaiting] = useState(false)
  const [isPlaying, setIsPlaying] = useState(false)
  const [time, setTime] = useState(0)
  const [duration, setDuration] = useState(0)
  const [loadedTo, setLoadedTo] = useState(0)
  const [volume, setVolume] = useState(1)
  const [isMuted, setIsMuted] = useState(false)
  const [speed, setSpeed] = useState(1)
  const [isFullscreen, setIsFullscreen] = useState(false)
  const [isSmall, setIsSmall] = useState(false)

  const code = playableFiles(torrent).length > 1 ? episodeCode(file.path) : ''
  const name = describeTitle(torrent).text || episodeLabel(file.path, 0)
  const title = [name, code].filter(Boolean).join(' · ')

  const cast = useCast({ source, base: mediaBase, hls, title, video })
  const shownTime = cast.isConnected ? cast.time : time
  const shownDuration = cast.isConnected ? cast.duration : duration
  const isGoing = cast.isConnected ? !cast.isPaused : isPlaying

  // Set once the film is where it has to start: what it shows before is not a place to remember
  const startedSource = useRef('')
  const remembered = usePlaybackPosition({
    hash,
    file: file.id,
    isPlaying: isGoing,
    getTime: () => (startedSource.current === source ? shownTime : 0),
    getDuration: () => shownDuration,
  })
  // With another sound the film goes on from where it is
  const start = switched && remembered !== undefined ? switched.time : remembered

  const goToStart = useCallback(() => {
    if (!video || startedSource.current === source || start === undefined) return
    if (video.readyState < HTMLMediaElement.HAVE_METADATA) return
    startedSource.current = source
    if (!start) return
    video.currentTime = !switched && isNearEnd(start, video.duration) ? 0 : start
    setTime(video.currentTime)
  }, [source, start, switched, video])
  // the length of the film may be known before
  useEffect(goToStart, [goToStart])

  // Not as an attribute: React makes the element before it puts it into the page, and what it says until then is lost.
  useEffect(() => {
    if (hls || !video) return undefined
    video.src = source
    return () => {
      // the browser would go on loading the file until it cleans up
      video.pause()
      video.removeAttribute('src')
      video.load()
    }
  }, [hls, source, video])

  const stream = useHls({
    source: hls ? source : '',
    start,
    video,
    onFailed: isFinal => (isFinal ? setIsRefused(true) : setFailedSource(source)),
  })

  useEffect(() => {
    noteWatched(hash, file.id, usualAudio >= 0 ? usualAudio : undefined)
  }, [hash, file.id, usualAudio])

  // Nobody needs the film on the server after its end, or if it cannot be played here.
  const isOver = (isFailed || endedSource === source) && !cast.isConnected && !cast.isBusy
  useEffect(() => {
    if (!heartbeat || isOver) return undefined
    const timer = window.setInterval(() => void fetch(heartbeat, { cache: 'no-store' }).catch(() => {}), HEARTBEAT)
    return () => window.clearInterval(timer)
  }, [heartbeat, isOver])
  useRelease(release, cast.isConnected || cast.isBusy)

  // After casting the film goes on here from where it was on the TV
  const castTime = useRef(0)
  useEffect(() => {
    if (cast.isConnected) {
      castTime.current = cast.time || castTime.current
      return
    }
    if (castTime.current && video) {
      video.currentTime = castTime.current
      setTime(castTime.current)
    }
    castTime.current = 0
  }, [cast.isConnected, cast.time, video])

  // With GStreamer the subtitles are in the stream, else they are files next to the film.
  const subtitleFiles = useSubtitleFiles(hash, file.id)
  const [isSubtitlesOff, setIsSubtitlesOff] = useStored('isSubtitlesOff', false)
  const [chosenFile, setChosenFile] = useState<number>()
  const ownLanguage = Math.max(
    subtitleFiles.findIndex(({ lang }) => lang && lang === i18n.language),
    0,
  )
  const subtitles: { name?: string; lang?: string }[] = hls ? stream.tracks : subtitleFiles
  const subtitle = hls ? stream.track : subtitleFiles.length ? (chosenFile ?? (isSubtitlesOff ? -1 : ownLanguage)) : -1
  const shownFile = hls ? undefined : subtitleFiles[subtitle]
  const chooseSubtitle = (index: number) => {
    if (hls) {
      stream.chooseTrack(index)
      return
    }
    setChosenFile(index)
    setIsSubtitlesOff(index < 0)
  }

  const audioTracks =
    useQuery({
      queryKey: ['probe', hash, file.id],
      queryFn: async () => audioTracksOf(await get<Record<string, unknown>>(gstProbe(hash, file.id))),
      enabled: hls && !isLoading,
      staleTime: Infinity,
      retry: false,
    }).data || []
  const audio = wantedAudio >= 0 ? wantedAudio : stream.servedAudio
  const chooseAudio = (number: number) => {
    if (number === audio || !video) return
    stream.keepTrack()
    noteWatched(hash, file.id, number)
    setSwitched({ audio: number, time: video.currentTime })
  }

  const files = useMemo(() => playableFiles(torrent).filter(other => canPlayHere(other, runtime)), [torrent, runtime])
  const next = files[files.findIndex(({ id }) => id === file.id) + 1]
  const hasNext = files.some(({ id }) => id === file.id) && Boolean(next)

  const cache = useCache(hash, 2000)
  const bitRate = useBitRate(hash)
  const status = cache && !cast.isConnected ? swarmText(cache, bitRate, t) : ''

  const toggle = () => {
    if (cast.isConnected) cast.toggle()
    else if (video?.paused) void video.play()?.catch(() => {})
    else video?.pause()
  }

  // A jump is expensive for the server, so it waits for the end of the movement.
  const [aimed, setAimed] = useState<number>()
  const aim = useRef(0)
  const seek = (place: number) => {
    window.clearTimeout(aim.current)
    setAimed(undefined)
    if (cast.isConnected) {
      cast.seek(place)
    } else if (video) {
      video.currentTime = place
      setTime(place)
    }
  }
  const aimAt = (place: number) => {
    window.clearTimeout(aim.current)
    setAimed(place)
    aim.current = window.setTimeout(() => seek(place), SEEK_AFTER)
  }
  useEffect(() => () => window.clearTimeout(aim.current), [])
  // several presses of a key are one jump
  const skip = (seconds: number) =>
    shownDuration > 0 && aimAt(Math.min(Math.max((aimed ?? shownTime) + seconds, 0), shownDuration))

  const toggleMute = () => {
    if (!video) return
    video.muted = !isMuted
    // the slider at its lowest place has muted it as well
    if (isMuted && !video.volume) video.volume = volume
    setIsMuted(!isMuted)
  }

  useEffect(() => {
    const update = () => setIsFullscreen(Boolean(document.fullscreenElement))
    document.addEventListener('fullscreenchange', update)
    return () => document.removeEventListener('fullscreenchange', update)
  }, [])
  const box = useRef<HTMLDivElement>(null)
  const toggleFullscreen = () => {
    if (document.fullscreenElement) {
      void document.exitFullscreen()
      return
    }
    const page = box.current?.closest<HTMLElement>('.player')
    if (page?.requestFullscreen) void page.requestFullscreen().catch(() => {})
    // an iPhone can only do that with the video
    else (video as { webkitEnterFullscreen?: () => void } | null)?.webkitEnterFullscreen?.()
  }
  const close = () => {
    if (document.fullscreenElement) void document.exitFullscreen().catch(() => {})
    onClose()
  }

  // The controls go away while a film is playing and nobody touches anything.
  const [isTouched, setIsTouched] = useState(true)
  const hiding = useRef(0)
  const touch = useCallback(() => {
    setIsTouched(true)
    window.clearTimeout(hiding.current)
    hiding.current = window.setTimeout(() => setIsTouched(false), HIDE_AFTER)
  }, [])
  useEffect(() => {
    touch()
    return () => window.clearTimeout(hiding.current)
  }, [touch])
  const isShown = isTouched || !isGoing || isLoading || isWaiting || isFailed || cast.isConnected

  const press = (event: KeyboardEvent) => {
    touch()
    const action = KEYS[event.key] || NUMBERS[event.keyCode]
    const target = event.target as HTMLElement
    if (!action || event.ctrlKey || event.metaKey || event.altKey) return
    // a button is pressed with the space key, and the volume has arrows of its own
    if (event.key === ' ' && target.closest('button, a')) return
    if (action !== 'close' && target.closest('.player-volume')) return
    event.preventDefault()
    event.stopPropagation()
    if (action === 'toggle') toggle()
    if (action === 'back') skip(-SKIP)
    if (action === 'forward') skip(SKIP)
    if (action === 'fullscreen') toggleFullscreen()
    if (action === 'mute') toggleMute()
    if (action === 'close') close()
  }

  const clickFilm = (event: PointerEvent) => {
    // a finger shows and hides the controls, a mouse stops the film
    if (event.pointerType === 'touch') {
      if (isShown && isGoing) setIsTouched(false)
      else touch()
    } else if (!event.button) {
      toggle()
    }
  }

  const place = aimed ?? shownTime
  const percent = (value: number) => (shownDuration > 0 ? Math.min((value / shownDuration) * 100, 100) : 0)
  const castName = cast.isConnected
    ? 'Disconnect'
    : cast.isBusy
      ? 'Connecting'
      : cast.error || (!cast.isReady ? 'Loading' : !cast.isAvailable ? 'NoDevices' : 'Start')
  const button = (icon: IconName, label: string, onClick: () => void, isDisabled = false) => (
    <Round icon={icon} label={label} onClick={onClick} isDisabled={isDisabled} />
  )

  return (
    <Window
      title={title}
      isSmall={isSmall && !isFullscreen}
      className={isShown ? '' : 'player-quiet'}
      onKeyDown={press}
      onPointerMove={touch}
    >
      <div ref={box} className='player-film' onPointerUp={clickFilm} onDoubleClick={toggleFullscreen}>
        <video
          ref={setVideo}
          autoPlay
          playsInline
          onTimeUpdate={({ currentTarget }) => setTime(currentTarget.currentTime)}
          onProgress={({ currentTarget: { buffered, currentTime } }) => {
            for (let i = 0; i < buffered.length; i += 1) {
              if (buffered.start(i) <= currentTime + 1 && buffered.end(i) >= currentTime) setLoadedTo(buffered.end(i))
            }
          }}
          onDurationChange={({ currentTarget: { duration: seconds } }) => {
            // it may only be known later, or not at all
            if (!(seconds > 0 && seconds < Infinity)) return
            setDuration(seconds)
            noteDuration(hash, file.id, seconds)
          }}
          onLoadedMetadata={({ currentTarget }) => {
            // another source sets it back
            currentTarget.playbackRate = speed
            setLoadedSource(source)
            goToStart()
          }}
          onPlay={() => {
            setIsPlaying(true)
            setEndedSource('')
          }}
          onPause={() => setIsPlaying(false)}
          onSeeking={() => setEndedSource('')}
          onEnded={() => setEndedSource(source)}
          onWaiting={() => setIsWaiting(true)}
          onPlaying={() => setIsWaiting(false)}
          onCanPlay={() => setIsWaiting(false)}
          onError={() => !stream.hasOwnErrors() && setFailedSource(source)}
        >
          {/* only this one: browsers may show another in their own language as well */}
          {shownFile && (
            <track
              key={shownFile.src}
              ref={showTrack}
              kind='captions'
              srcLang={shownFile.lang || undefined}
              label={shownFile.name}
              src={shownFile.src}
              default
            />
          )}
        </video>
      </div>

      {(isLoading || isWaiting) && !isFailed && !cast.isConnected && (
        <div className='player-middle'>
          <div className='spinner' role='status' aria-label={t('Loading')} />
        </div>
      )}
      {cast.isConnected && (
        <div className='player-middle player-casting'>
          <Icon name='cast' />
        </div>
      )}
      {isFailed && !cast.isConnected && (
        <div className='player-middle player-failed' role='alert'>
          <p>{t('PlaybackFailed')}</p>
          <a className='button' href={link} target='_blank' rel='noreferrer'>
            <Icon name='open' />
            {t('OpenLink')}
          </a>
        </div>
      )}

      <div className='player-top'>
        {button('back', t('Close'), close)}
        <div className='player-title'>
          <h2>{title}</h2>
          <p>{status}</p>
        </div>
        {button(
          'cast',
          t(`GoogleCast.${castName}`),
          cast.isConnected ? cast.disconnect : () => void cast.start(),
          !cast.isConnected && !cast.error && (!cast.isAvailable || cast.isBusy),
        )}
        {canBeSmall() &&
          !isFullscreen &&
          button(isSmall ? 'fullscreen' : 'small', t(isSmall ? 'BigPlayer' : 'SmallPlayer'), () =>
            setIsSmall(!isSmall),
          )}
      </div>

      <div className='player-bottom'>
        {cast.error && cast.error !== 'HTTPS' && cast.error !== 'Unavailable' && (
          <p className='player-note' role='status'>
            {t(`GoogleCast.${cast.error}`)}
          </p>
        )}
        <input
          type='range'
          className='player-line'
          aria-label={t('Position')}
          aria-valuetext={`${shortTime(place)} / ${shortTime(shownDuration)}`}
          min={0}
          max={Math.floor(shownDuration) || 0}
          value={Math.min(place, shownDuration || 0)}
          disabled={!shownDuration || (cast.isConnected && !cast.canSeek)}
          style={{ '--seen': `${percent(place)}%`, '--loaded': `${percent(loadedTo)}%` } as CSSProperties}
          onChange={event => aimAt(Number(event.target.value))}
          onPointerUp={() => aimed !== undefined && seek(aimed)}
        />
        <div className='player-buttons'>
          {button('back10', t('Rewind-10-Sec'), () => skip(-SKIP))}
          <button
            type='button'
            className='round player-play'
            title={t(isGoing ? 'Pause' : 'Play')}
            aria-label={t(isGoing ? 'Pause' : 'Play')}
            disabled={cast.isConnected && !cast.canPause}
            onClick={toggle}
          >
            <Icon name={isGoing ? 'pause' : 'play'} />
          </button>
          {button('forward10', t('Forward-10-Sec'), () => skip(SKIP))}
          {hasNext &&
            button('nextFile', `${t('NextFile')}: ${episodeLabel(next.path, files.indexOf(next))}`, () =>
              playing.set({ torrent, file: next, audio: wantedAudio >= 0 ? wantedAudio : undefined }),
            )}
          <span className='player-time'>
            {shortTime(place)} <span>/ {shortTime(shownDuration)}</span>
          </span>
          <span className='player-gap' />
          <span className='player-loudness'>
            {button(
              isMuted || !volume ? 'muted' : 'volume',
              t(isMuted ? 'Unmute' : 'Mute'),
              toggleMute,
              cast.isConnected,
            )}
            <input
              type='range'
              className='player-line player-volume'
              aria-label={t('Volume')}
              min={0}
              max={100}
              value={isMuted ? 0 : Math.round(volume * 100)}
              disabled={cast.isConnected}
              style={{ '--seen': `${isMuted ? 0 : volume * 100}%`, '--loaded': '0%' } as CSSProperties}
              onChange={event => {
                if (!video) return
                const loudness = Number(event.target.value) / 100
                video.volume = loudness
                video.muted = !loudness
                setVolume(loudness || volume)
                setIsMuted(!loudness)
              }}
            />
          </span>
          {audioTracks.length > 1 && !cast.isConnected && (
            <Menu
              label={t('GStreamer.AudioTrack')}
              items={audioTracks.map((track, index) => {
                const number = audioTrackNumber(track, index)
                const { name: label, details } = audioTrackLabel(track, index, t)
                return { label, details, isChecked: number === audio, onClick: () => chooseAudio(number) }
              })}
            >
              <Icon name='sound' />
            </Menu>
          )}
          {subtitles.length > 0 && !cast.isConnected && (
            <Menu
              label={t('MediaInfo.Subtitles')}
              className={`round ${subtitle >= 0 ? 'player-on' : ''}`}
              items={[
                { label: t('None'), isChecked: subtitle < 0, onClick: () => chooseSubtitle(-1) },
                ...subtitles.map((track, index) => ({
                  label: subtitleName(track),
                  isChecked: index === subtitle,
                  onClick: () => chooseSubtitle(index),
                })),
              ]}
            >
              <Icon name='subtitles' />
            </Menu>
          )}
          {!cast.isConnected && (
            <Menu
              label={t('PlaybackSpeed')}
              items={SPEEDS.map(value => ({
                label: `${value}×`,
                isChecked: value === speed,
                onClick: () => {
                  if (video) video.playbackRate = value
                  setSpeed(value)
                },
              }))}
            >
              <span className='player-speed'>{speed}×</span>
            </Menu>
          )}
          {document.pictureInPictureEnabled &&
            !cast.isConnected &&
            !isSmall &&
            button('pictureInPicture', t('PIP'), () => void video?.requestPictureInPicture().catch(() => {}))}
          <a className='round player-download' href={link} download title={t('Download')} aria-label={t('Download')}>
            <Icon name='download' />
          </a>
          {button(
            isFullscreen ? 'exitFullscreen' : 'fullscreen',
            t(isFullscreen ? 'ExitFullscreen' : 'Fullscreen'),
            toggleFullscreen,
          )}
        </div>
      </div>
    </Window>
  )
}

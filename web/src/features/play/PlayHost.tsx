import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { get } from '~/lib/api'
import { audioTrackLabel, audioTrackNumber, audioTracksOf, type Probed } from '~/lib/audioTracks'
import { canPlayHere, playableFiles } from '~/lib/files'
import { formatSize } from '~/lib/format'
import { gstProbe, isRefusal, needsGStreamer, useGstRuntime } from '~/lib/gstreamer'
import { useMediaBase } from '~/lib/mediaBase'
import { COPY_LINK, fileLink, playOutside, usePlayAction } from '~/lib/players'
import { episodeLabel } from '~/lib/titles'
import { getTorrent } from '~/lib/torrents'
import type { TorrentFile } from '~/lib/types'
import { useViewed } from '~/lib/viewed'
import { readWatchHistory } from '~/lib/watchHistory'
import { Dialog } from '~/ui/Dialog'
import { Icon } from '~/ui/Icon'
import { Spinner } from '~/ui/parts'
import { toast } from '~/ui/toast'
import { playing, request, type Request } from './play'
import './play.css'

const wait = (milliseconds: number, signal: AbortSignal) =>
  new Promise<void>((resolve, reject) => {
    const timer = window.setTimeout(resolve, milliseconds)
    signal.addEventListener('abort', () => {
      window.clearTimeout(timer)
      reject(new Error('closed'))
    })
  })

// Asks until there is an answer that is good for something. The first ones wake the torrent.
const askUntil = async <T,>(
  ask: () => Promise<T | undefined>,
  { times, every, signal }: { times: number; every: number; signal: AbortSignal },
) => {
  for (let left = times; left > 0; left -= 1) {
    const answer = await ask().catch(() => undefined)
    if (answer || signal.aborted) return answer
    if (left > 1) await wait(every, signal)
  }
  return undefined
}

interface ChoiceProps {
  wanted: Request
  onClose: () => void
}

const Choice = ({ wanted, onClose }: ChoiceProps) => {
  const { t } = useTranslation()
  const { torrent } = wanted
  const { hash } = torrent
  const action = usePlayAction()
  const runtime = useGstRuntime()
  const mediaBase = useMediaBase()
  const viewed = useViewed().filter(file => file.hash === hash)
  // null until they are known
  const [files, setFiles] = useState<TorrentFile[] | null>(() => {
    const known = wanted.file ? [wanted.file] : playableFiles(torrent)
    return known.length ? known : null
  })
  const [chosen, setChosen] = useState(wanted.file)
  const [tracks, setTracks] = useState<Probed[]>()

  const isUnknown = Boolean(runtime.isUnknown) && !action
  const usable = isUnknown ? undefined : files?.filter(file => action || canPlayHere(file, runtime))
  const file = usable && (usable.length === 1 ? usable[0] : usable.find(({ id }) => id === chosen?.id))
  const isProbed = Boolean(file && !action && needsGStreamer(file.path, runtime))
  const lastAudio = readWatchHistory()[hash]?.audio
  const isAsked = isProbed && !wanted.isResumed && lastAudio === undefined
  const isNothing = usable?.length === 0

  useEffect(() => {
    if (files) return undefined
    const closed = new AbortController()
    askUntil(
      async () => {
        const found = await getTorrent(hash, closed.signal)
        return found?.file_stats?.length ? playableFiles(found) : undefined
      },
      { times: 60, every: 1000, signal: closed.signal },
    )
      .then(found => !closed.signal.aborted && setFiles(found || []))
      .catch(() => {})
    return () => closed.abort()
  }, [files, hash])

  useEffect(() => {
    if (!isNothing) return
    toast(t('PlaybackFailed'))
    onClose()
  }, [isNothing, onClose, t])

  // A film that nobody has loaded yet cannot be probed at once.
  const probed = isAsked ? file?.id : undefined
  useEffect(() => {
    if (probed === undefined) return undefined
    const closed = new AbortController()
    const ask = () =>
      get<Record<string, unknown>>(gstProbe(hash, probed), undefined, closed.signal).catch((error: Error) => {
        if (isRefusal(error.message)) return {}
        throw error
      })
    askUntil(ask, { times: 20, every: 1500, signal: closed.signal })
      .then(probe => !closed.signal.aborted && setTracks(audioTracksOf(probe)))
      .catch(() => {})
    return () => closed.abort()
  }, [hash, probed])

  // Without a choice it is played at once.
  const isReady = Boolean(file) && (!isAsked || (tracks && tracks.length < 2))
  const only = tracks?.length === 1 ? audioTrackNumber(tracks[0], -1) : undefined
  useEffect(() => {
    if (!file || !isReady) return
    if (action) {
      const copied = playOutside(action, fileLink(hash, file), mediaBase)
      if (action === COPY_LINK) void copied?.then(isDone => toast(t(isDone ? 'Copied' : 'CopyFailed')))
    } else {
      playing.set({ ...wanted, file, audio: isAsked ? only : lastAudio })
    }
    onClose()
  }, [file, isReady, action, hash, mediaBase, wanted, isAsked, only, lastAudio, onClose, t])

  if (isReady || isNothing || isUnknown) return null

  if (file && tracks) {
    return (
      <Dialog title={t('ChooseSound')} onClose={onClose}>
        <div className='choices'>
          {tracks.map((track, index) => {
            const number = audioTrackNumber(track, index)
            const { name, details } = audioTrackLabel(track, index, t)
            return (
              <button
                key={number}
                type='button'
                className='choice'
                data-first={index === 0 || undefined}
                onClick={() => {
                  playing.set({ ...wanted, file, audio: number })
                  onClose()
                }}
              >
                <Icon name='sound' />
                <span>
                  {name}
                  <small>{details}</small>
                </span>
              </button>
            )
          })}
        </div>
      </Dialog>
    )
  }

  if (!usable || file) {
    return (
      <Dialog title={torrent.title || torrent.name || t('Loading')} onClose={onClose}>
        <Spinner />
        <p className='soft choices-hint'>{t(file ? 'LookingForSound' : 'LookingForFiles')}</p>
      </Dialog>
    )
  }

  const isViewed = ({ id }: TorrentFile) => viewed.some(known => known.file_index === id)
  // the one after the last that was watched
  const lastViewed = usable.reduce((last, item, index) => (isViewed(item) ? index : last), -1)
  const next = Math.min(lastViewed + 1, usable.length - 1)
  return (
    <Dialog title={torrent.title || torrent.name || t('ChooseFile')} onClose={onClose}>
      <div className='choices'>
        {usable.map((item, index) => (
          <button
            key={item.id}
            type='button'
            className='choice'
            data-first={index === next || undefined}
            onClick={() => setChosen(item)}
          >
            <Icon name='play' />
            <span>
              {episodeLabel(item.path, index)}
              <small>{formatSize(item.length)}</small>
            </span>
            {isViewed(item) && (
              <span className='choice-viewed' title={t('Viewed')}>
                <Icon name='check' />
                <span className='hidden-text'>{t('Viewed')}</span>
              </span>
            )}
          </button>
        ))}
      </div>
    </Dialog>
  )
}

export const PlayHost = () => {
  const wanted = request.use()
  const close = () => request.set(null)
  return wanted && <Choice key={wanted.torrent.hash} wanted={wanted} onClose={close} />
}

import { useEffect, useRef, useState } from 'react'

import { castMedia, loadCastSdk, sdkWindow, type CastError, type Sdk } from './cast'

interface State {
  isReady: boolean
  // there are TVs
  isAvailable: boolean
  isBusy: boolean
  isConnected: boolean
  error: CastError | ''
  isPaused: boolean
  time: number
  duration: number
  canPause: boolean
  canSeek: boolean
}

const NOTHING: State = {
  isReady: false,
  isAvailable: false,
  isBusy: false,
  isConnected: false,
  error: '',
  isPaused: false,
  time: 0,
  duration: 0,
  canPause: false,
  canSeek: false,
}

interface Api {
  context: Sdk
  player: Sdk
  controller: Sdk
  update: () => void
  loadingSession?: Sdk
  pendingMedia?: ReturnType<typeof waitForMedia>
  activeRequest?: number
}

interface Owned {
  session: Sdk
  id: number
  url: string
  previousId?: number
  isWaitingForStatus: boolean
}

// Only the last request may load something
let latestRequest = 0

// That the TV has accepted a film and that it plays it are two events of the SDK.
const waitForMedia = (session: Sdk, url: string, isFresh: () => boolean) => {
  const previousId = session.getMediaSession()?.mediaSessionId
  const eventType = sdkWindow().cast.framework.SessionEventType.MEDIA_SESSION
  let isAccepted = false
  let isSettled = false
  let candidate: Sdk = null
  let timer = 0
  let resolve: (media: Sdk) => void = () => {}
  const promise = new Promise<Sdk>(settle => (resolve = settle))

  const finish = (media: Sdk) => {
    if (isSettled) return
    isSettled = true
    window.clearTimeout(timer)
    session.removeEventListener(eventType, onMedia)
    resolve(media)
  }
  const isOurs = (media: Sdk) => media?.media?.contentId === url && media.mediaSessionId !== previousId
  const check = () => {
    if (!isFresh()) {
      finish(null)
      return
    }
    const observed = session.getMediaSession()
    const media = observed && observed.mediaSessionId !== previousId ? observed : candidate || observed
    if (isAccepted && isOurs(media)) finish(media)
  }
  const onMedia = ({ mediaSession }: { mediaSession: Sdk }) => {
    candidate = isOurs(mediaSession) ? mediaSession : null
    check()
  }
  session.addEventListener(eventType, onMedia)

  return {
    promise,
    previousId,
    check,
    cancel: () => finish(null),
    accept: () => {
      isAccepted = true
      timer = window.setTimeout(() => finish(null), 15000)
      check()
    },
  }
}

interface Film {
  source: string
  base: string | null
  hls: boolean
  title: string
  video: HTMLVideoElement | null
}

// Google Cast: the player of the page becomes the remote control of the TV.
export const useCast = ({ source, base, hls, title, video }: Film) => {
  const [state, setState] = useState(NOTHING)
  const api = useRef<Api | null>(null)
  const owner = useRef<Owned | null>(null)
  const generation = useRef(0)
  const change = (part: Partial<State>) => setState(known => ({ ...known, ...part }))

  const ownsMedia = () => {
    const owned = owner.current
    const session = api.current?.context.getCurrentSession()
    const media = session?.getMediaSession()
    const isOurs = Boolean(
      owned && session === owned.session && media?.mediaSessionId === owned.id && media?.media?.contentId === owned.url,
    )
    if (owned && isOurs) owned.isWaitingForStatus = false
    return isOurs
  }

  // Another film never takes over what the one before has started
  useEffect(() => {
    generation.current += 1
    owner.current = null
    setState(NOTHING)
    let isGone = false
    let detach = () => {}
    loadCastSdk()
      .then(context => {
        if (isGone) return
        const { framework } = sdkWindow().cast
        const player = new framework.RemotePlayer()
        const controller = new framework.RemotePlayerController(player)
        const update = () => {
          if (isGone) return
          api.current?.pendingMedia?.check()
          const isOwned = ownsMedia()
          const waiting = owner.current
          const status = context.getCurrentSession()?.getMediaSession()
          const isWaiting =
            waiting?.isWaitingForStatus &&
            context.getCurrentSession() === waiting.session &&
            (!status || status.mediaSessionId === waiting.previousId)
          if (!isOwned && !isWaiting) owner.current = null
          change({
            isReady: true,
            isAvailable: context.getCastState() !== framework.CastState.NO_DEVICES_AVAILABLE,
            isConnected: isOwned && player.isConnected,
            isPaused: player.isPaused,
            time: Number.isFinite(player.currentTime) ? player.currentTime : 0,
            duration: Number.isFinite(player.duration) ? player.duration : 0,
            canPause: player.canPause,
            canSeek: player.canSeek,
          })
        }
        const onSession = () => {
          const known = api.current
          if (known?.loadingSession && context.getCurrentSession() !== known.loadingSession) {
            generation.current += 1
            known.pendingMedia?.cancel()
            known.pendingMedia = undefined
            known.activeRequest = undefined
            known.loadingSession = undefined
            change({ isBusy: false })
          }
          update()
        }
        api.current = { context, player, controller, update }
        const { CAST_STATE_CHANGED, SESSION_STATE_CHANGED } = framework.CastContextEventType
        const { ANY_CHANGE } = framework.RemotePlayerEventType
        context.addEventListener(CAST_STATE_CHANGED, update)
        context.addEventListener(SESSION_STATE_CHANGED, onSession)
        controller.addEventListener(ANY_CHANGE, update)
        detach = () => {
          context.removeEventListener(CAST_STATE_CHANGED, update)
          context.removeEventListener(SESSION_STATE_CHANGED, onSession)
          controller.removeEventListener(ANY_CHANGE, update)
        }
        update()
      })
      .catch(({ message }) => {
        if (!isGone) setState({ ...NOTHING, error: message })
      })
    return () => {
      isGone = true
      generation.current += 1
      owner.current = null
      api.current?.pendingMedia?.cancel()
      api.current = null
      detach()
    }
  }, [source, base, hls])

  const start = async () => {
    const known = api.current
    if (!known) {
      change({ error: window.isSecureContext ? 'Unavailable' : 'HTTPS' })
      return
    }
    if (known.activeRequest) return
    const token = generation.current
    const request = (latestRequest += 1)
    known.activeRequest = request
    const isFresh = () => token === generation.current && request === latestRequest && api.current === known
    let isLoading = false
    try {
      const { url, mime } = castMedia(source, base, hls)
      change({ isBusy: true, error: '' })
      // Nothing may be waited for before this: it needs the click of the user.
      await known.context.requestSession()
      if (!isFresh()) return
      const session = known.context.getCurrentSession()
      if (!session) throw new Error('Load')
      known.loadingSession = session
      isLoading = true
      const { media: types } = sdkWindow().chrome.cast
      const media = new types.MediaInfo(url, mime)
      media.metadata = new types.GenericMediaMetadata()
      media.metadata.title = title
      const load = new types.LoadRequest(media)
      load.currentTime = Number.isFinite(video?.currentTime) ? Math.max(0, video!.currentTime) : 0
      load.autoplay = !video?.paused
      const pendingMedia = waitForMedia(session, url, isFresh)
      known.pendingMedia = pendingMedia
      const isStillHere = () => isFresh() && known.context.getCurrentSession() === session
      await session.loadMedia(load)
      if (!isStillHere()) return
      pendingMedia.accept()
      const accepted = await pendingMedia.promise
      if (!isStillHere()) return
      if (!accepted) throw new Error('Load')
      const { previousId } = pendingMedia
      owner.current = { session, id: accepted.mediaSessionId, url, previousId, isWaitingForStatus: true }
      video?.pause()
      known.update()
    } catch (error) {
      if (!isFresh()) return
      const { message, code = error } = (error || {}) as { message?: string; code?: unknown }
      const isCancelled = code === sdkWindow().chrome?.cast?.ErrorCode.CANCEL
      const isKnown = message === 'Url' || message === 'Media'
      change({ error: isCancelled ? '' : isKnown ? message : isLoading ? 'Load' : 'Session' })
    } finally {
      if (api.current === known && known.activeRequest === request) {
        known.pendingMedia?.cancel()
        known.pendingMedia = undefined
        known.activeRequest = undefined
        known.loadingSession = undefined
        change({ isBusy: false })
      }
    }
  }

  const toggle = () => {
    if (ownsMedia() && api.current?.player.canPause) api.current.controller.playOrPause()
  }
  const seek = (time: number) => {
    if (!ownsMedia() || !api.current?.player.canSeek || !Number.isFinite(time)) return
    const { player, controller } = api.current
    player.currentTime = Math.min(Math.max(0, time), player.duration || 0)
    controller.seek()
  }
  const disconnect = () => {
    if (!ownsMedia()) return
    owner.current?.session.endSession(true)
    owner.current = null
    api.current?.update()
  }
  return { ...state, start, toggle, seek, disconnect }
}

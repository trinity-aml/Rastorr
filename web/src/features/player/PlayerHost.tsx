import { lazy, Suspense, useCallback } from 'react'

import { playing } from '~/features/play/play'

// It brings a lot of code with it that nobody needs before
const Player = lazy(async () => ({ default: (await import('./Player')).Player }))

export const PlayerHost = () => {
  const film = playing.use()
  const close = useCallback(() => playing.set(null), [])
  return (
    <Suspense fallback={null}>
      {film && <Player key={`${film.torrent.hash}:${film.file.id}`} film={film} onClose={close} />}
    </Suspense>
  )
}

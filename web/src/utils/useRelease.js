import { useEffect, useRef } from 'react'

// How many players of this page use an address
const players = new Map()

// The request has to go on when the page is closed.
const release = src => fetch(src, { cache: 'no-store', keepalive: true }).catch(() => {})

// Asks for `src` once the player is closed, so that the server stops converting a film nobody
// watches. `isKept` says that a TV goes on playing it.
const useRelease = (src, isOpen, isKept) => {
  const kept = useRef(false)

  useEffect(() => {
    kept.current = isKept
  }, [isKept])

  useEffect(() => {
    if (!isOpen || !src) return undefined

    // a page that is kept by the browser may come back with its player
    const onPageHide = ({ persisted }) => {
      if (!persisted && !kept.current) release(src)
    }
    players.set(src, (players.get(src) || 0) + 1)
    window.addEventListener('pagehide', onPageHide)

    return () => {
      window.removeEventListener('pagehide', onPageHide)
      players.set(src, players.get(src) - 1)
      if (kept.current) return
      // the player of another episode or sound track may take the place of this one at once
      window.setTimeout(() => {
        if (players.get(src)) return
        players.delete(src)
        release(src)
      }, 0)
    }
  }, [src, isOpen])
}

export default useRelease

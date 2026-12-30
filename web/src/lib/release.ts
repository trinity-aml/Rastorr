import { useEffect, useLayoutEffect, useRef } from 'react'

// How many players of this page use an address
const players = new Map<string, number>()

// The request has to go on when the page is closed.
const release = (address: string) => void fetch(address, { cache: 'no-store', keepalive: true }).catch(() => {})

// Asks for `address` once the player is closed, so that the server stops converting a film nobody watches. `isKept`
// says that a TV goes on playing it.
export const useRelease = (address: string, isKept: boolean) => {
  const kept = useRef(false)

  useLayoutEffect(() => {
    kept.current = isKept
  }, [isKept])

  useEffect(() => {
    if (!address) return undefined

    // a page that is kept by the browser may come back with its player
    const onPageHide = ({ persisted }: PageTransitionEvent) => {
      if (!persisted && !kept.current) release(address)
    }
    players.set(address, (players.get(address) || 0) + 1)
    window.addEventListener('pagehide', onPageHide)

    return () => {
      window.removeEventListener('pagehide', onPageHide)
      const others = players.get(address)! - 1
      if (others) players.set(address, others)
      else players.delete(address)
      if (kept.current) return
      // the player of another episode or sound track may take the place of this one at once
      window.setTimeout(() => {
        if (!players.has(address)) release(address)
      }, 0)
    }
  }, [address])
}

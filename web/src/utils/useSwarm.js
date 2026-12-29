import { useEffect, useState } from 'react'

import { cacheHost } from './Hosts'

const EVERY = 2000

// How the download of a torrent goes: the answer of `/cache`, or null while nothing is known.
const useSwarm = (hash, isWanted) => {
  const [swarm, setSwarm] = useState(null)

  useEffect(() => {
    if (!isWanted || !hash) return undefined
    const request = new AbortController()
    let timer
    const load = async () => {
      try {
        const answer = await fetch(cacheHost(), {
          method: 'POST',
          body: JSON.stringify({ action: 'get', hash }),
          signal: request.signal,
        })
        const { Torrent, Filled, Capacity } = answer.ok ? await answer.json() : {}
        if (!request.signal.aborted) setSwarm(Torrent ? { torrent: Torrent, filled: Filled, capacity: Capacity } : null)
      } catch {
        // the player says itself when it cannot go on
      }
      // the next one only after the answer, however slow the server is
      if (!request.signal.aborted) timer = window.setTimeout(load, EVERY)
    }
    load()
    return () => {
      request.abort()
      window.clearTimeout(timer)
      setSwarm(null)
    }
  }, [hash, isWanted])

  return swarm
}

export default useSwarm

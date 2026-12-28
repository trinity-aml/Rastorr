import { useCallback, useEffect, useState } from 'react'

const SHARED = ['share_url', 'share_text', 'share_title']
const PARAMETERS = ['torrent', ...SHARED]
// What a shared text can have in it
const LINKS = [/magnet:\?\S+/i, /torrs:\/\/\S+/i, /https?:\/\/\S+/i, /\b[0-9a-f]{40}\b/i]

// The link to a torrent that the page was opened with, or '' if there is none.
export const linkInAddress = address => {
  const query = new URL(address, window.location.href).searchParams
  const link = query.get('torrent')
  // sites may only have schemes of their own that begin with web+
  if (link) return link.trim().replace(/^web\+/i, '')
  const text = SHARED.map(name => query.get(name) || '').join('\n')
  return LINKS.map(pattern => text.match(pattern)?.[0]).find(Boolean) || ''
}

// What the page has to add when the system opens a magnet link or a .torrent file with it, or when
// something is shared with it: `{ source }` or `{ files }`. Browsers do that for an installed page.
const useLaunch = () => {
  const [launch, setLaunch] = useState(null)

  useEffect(() => {
    let isActive = true
    const openAddress = address => {
      const source = linkInAddress(address)
      if (source && isActive) setLaunch({ source })
    }

    openAddress(window.location.href)
    const query = new URLSearchParams(window.location.search)
    if (PARAMETERS.some(name => query.has(name))) {
      // or it would be added again when the page is reloaded
      PARAMETERS.forEach(name => query.delete(name))
      const rest = query.toString()
      window.history.replaceState(null, '', `${window.location.pathname}${rest ? `?${rest}` : ''}`)
    }

    window.launchQueue?.setConsumer(async ({ files, targetURL }) => {
      if (!files?.length) {
        if (targetURL) openAddress(targetURL)
        return
      }
      const opened = await Promise.all(files.map(file => file.getFile()))
      if (isActive) setLaunch({ files: opened })
    })
    return () => {
      isActive = false
    }
  }, [])

  const forget = useCallback(() => setLaunch(null), [])
  return [launch, forget]
}

export default useLaunch

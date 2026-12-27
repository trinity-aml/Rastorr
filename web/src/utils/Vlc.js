import { externalLink } from './MediaBase'
import { isLinuxDesktop } from './Utils'

// The scheme of VLC on Linux for HTTP: it registers this one, but not vlc://
export const LINUX_VLC_SCHEME = 'icyx'

// vlcLink returns a link that opens a file (a link to /stream with &play at the end) in VLC.
export const vlcLink = (link, base) => {
  const url = externalLink(link, base)
  if (!isLinuxDesktop()) return `vlc://${url}`
  // VLC cannot seek over icyx://, so it gets a playlist, where the file has its usual address.
  const playlist = `${url.host}${url.pathname}.m3u${url.search.replace(/&play$/, '&m3u')}`
  // There is no such scheme for HTTPS: the browser opens or saves the playlist.
  return `${url.protocol === 'http:' ? LINUX_VLC_SCHEME : 'https'}://${playlist}`
}

import { externalLink } from './MediaBase'
import { isLinuxDesktop } from './Utils'

// The scheme of VLC on Linux for HTTP: it registers this one, but not vlc://
export const LINUX_VLC_SCHEME = 'icyx'

// There is no such scheme for HTTPS: the browser opens or saves the playlist.
const linuxLink = url =>
  `${url.protocol === 'http:' ? LINUX_VLC_SCHEME : 'https'}://${url.host}${url.pathname}${url.search}`

// vlcLink returns a link that opens a file (a link to /stream with &play at the end) in VLC.
export const vlcLink = (link, base) => {
  const url = externalLink(link, base)
  if (!isLinuxDesktop()) return `vlc://${url}`
  // VLC cannot seek over icyx://, so it gets a playlist, where the file has its usual address.
  url.pathname += '.m3u'
  url.search = url.search.replace(/&play$/, '&m3u')
  return linuxLink(url)
}

// vlcPlaylistLink returns a link that opens a playlist of the server in VLC.
export const vlcPlaylistLink = (link, base) => {
  const url = externalLink(link, base)
  return isLinuxDesktop() ? linuxLink(url) : `vlc://${url}`
}

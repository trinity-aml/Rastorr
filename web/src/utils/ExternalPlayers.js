import { playlistTorrHost, streamHost } from './Hosts'
import { externalLink } from './MediaBase'
import { isAndroid, isAppleDevice, isMacOS } from './Utils'
import { vlcLink, vlcPlaylistLink } from './Vlc'

const always = () => true
const isAppleOrAndroid = () => isAppleDevice() || isAndroid()

const callback = scheme => (link, base) =>
  `${scheme}://x-callback-url/play?url=${encodeURIComponent(externalLink(link, base).toString())}`

const baseName = path => path.split('\\').pop().split('/').pop()

export const fileLink = (hash, { id, path }) =>
  `${streamHost()}/${encodeURIComponent(baseName(path))}?link=${hash}&index=${id}&play`

export const playlistLink = (hash, name, fileId) =>
  `${playlistTorrHost()}/${encodeURIComponent(name || 'file')}.m3u?link=${hash}&index=${fileId}&m3u`

// Longer addresses are cut by some systems
const MAX_INFUSE_LINK = 65536

// Infuse does not open playlists, but takes several files in one address.
const infusePlaylist = ({ hash, files, base }) => {
  let list = ''
  files.every((file, index) => {
    const url = encodeURIComponent(externalLink(fileLink(hash, file), base).toString())
    const next = `${list}${index ? '&' : ''}url=${url}&filename=${encodeURIComponent(baseName(file.path))}`
    if (index && next.length > MAX_INFUSE_LINK) return false
    list = next
    return true
  })
  return `infuse://x-callback-url/play?${list}`
}

const iina = (link, base) => `iina://weblink?url=${encodeURIComponent(externalLink(link, base).toString())}`

// `setting` is where the choice of the user is stored; `playlist` opens several files one after another
const PLAYERS = [
  { name: 'Infuse', setting: 'isInfuseUsed', isFor: isAppleDevice, file: callback('infuse'), playlist: infusePlaylist },
  { name: 'SenPlayer', setting: 'isSenPlayerUsed', isFor: isAppleDevice, file: callback('senplayer') },
  { name: 'VidHub', setting: 'isVidHubUsed', isFor: isAppleOrAndroid, file: callback('open-vidhub') },
  { name: 'Movento', setting: 'isMoventoUsed', isFor: isAppleDevice, file: callback('movento') },
  {
    name: 'VLC',
    setting: 'isVlcUsed',
    isFor: always,
    file: vlcLink,
    playlist: ({ link, base }) => vlcPlaylistLink(link, base),
  },
  { name: 'IINA', setting: 'isIinaUsed', isFor: isMacOS, file: iina, playlist: ({ link, base }) => iina(link, base) },
]

export const playersOfSystem = () => PLAYERS.filter(({ isFor }) => isFor())

// The players that the user has switched on and that exist for this system.
export const externalPlayers = () =>
  playersOfSystem().filter(({ setting }) => JSON.parse(localStorage.getItem(setting)))

// Links that open a playlist of the server, for the players that take one.
export const linkPlayers = (link, base) =>
  externalPlayers()
    .filter(({ playlist }) => playlist && playlist !== infusePlaylist)
    .map(({ name, playlist }) => ({ name, href: playlist({ link, base }) }))

// Links that open `files` one after another, for the players that can do it.
export const playlistPlayers = ({ hash, name, files, base }) => {
  const link = playlistLink(hash, name, files[0].id)
  return externalPlayers()
    .filter(({ playlist }) => playlist)
    .map(player => ({ name: player.name, href: player.playlist({ hash, files, link, base }) }))
}

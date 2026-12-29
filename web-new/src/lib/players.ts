import { urls } from './api'
import { copyText } from './copy'
import { externalLink } from './mediaBase'
import { isAndroid, isApple, isLinuxDesktop, isMacOS } from './platform'
import { readStored, useStored } from './stored'
import { baseName } from './titles'
import type { TorrentFile } from './types'

type Base = string | null | undefined
type File = Pick<TorrentFile, 'id' | 'path'>

export const fileLink = (hash: string, { id, path }: File) =>
  `${urls.stream()}/${encodeURIComponent(baseName(path))}?link=${hash}&index=${id}&play`

export const playlistLink = (hash: string, name: string, from?: number) =>
  `${urls.stream()}/${encodeURIComponent(name || 'file')}.m3u?link=${hash}${from === undefined ? '' : `&index=${from}`}&m3u`

// VLC on Linux registers this scheme for HTTP, but not vlc://. There is none for HTTPS: the browser opens or
// saves the playlist.
const linuxLink = (url: URL) =>
  `${url.protocol === 'http:' ? 'icyx' : 'https'}://${url.host}${url.pathname}${url.search}`

export const vlcLink = (link: string, base: Base) => {
  const url = externalLink(link, base)
  if (!isLinuxDesktop()) return `vlc://${url}`
  // It cannot seek over icyx://, so it gets a playlist, where the file has its usual address.
  url.pathname += '.m3u'
  url.search = url.search.replace(/&play$/, '&m3u')
  return linuxLink(url)
}

const vlcPlaylist = (link: string, base: Base) => {
  const url = externalLink(link, base)
  return isLinuxDesktop() ? linuxLink(url) : `vlc://${url}`
}

const encoded = (link: string, base: Base) => encodeURIComponent(externalLink(link, base).toString())
const callback = (scheme: string) => (link: string, base: Base) =>
  `${scheme}://x-callback-url/play?url=${encoded(link, base)}`
const iina = (link: string, base: Base) => `iina://weblink?url=${encoded(link, base)}`

// Longer addresses are cut by some systems
const LONGEST = 65536

// Infuse opens no playlists, but takes several files in one address.
const infuseFiles = (hash: string, files: File[], base: Base) => {
  let list = ''
  files.every((file, index) => {
    const item = `url=${encoded(fileLink(hash, file), base)}&filename=${encodeURIComponent(baseName(file.path))}`
    const next = `${list}${index ? '&' : ''}${item}`
    if (index && next.length > LONGEST) return false
    list = next
    return true
  })
  return `infuse://x-callback-url/play?${list}`
}

interface Player {
  name: string
  // where the choice of the user is stored
  setting: string
  isFor: () => boolean
  file: (link: string, base: Base) => string
  // opens a playlist of the server
  playlist?: (link: string, base: Base) => string
  files?: (hash: string, files: File[], base: Base) => string
  hint: string
  label: string
}

const texts = (name: string) => ({ label: `SettingsDialog.Use${name}`, hint: `SettingsDialog.Use${name}Hint` })

const PLAYERS: Player[] = [
  {
    name: 'Infuse',
    setting: 'isInfuseUsed',
    isFor: isApple,
    file: callback('infuse'),
    files: infuseFiles,
    ...texts('Infuse'),
  },
  {
    name: 'SenPlayer',
    setting: 'isSenPlayerUsed',
    isFor: isApple,
    file: callback('senplayer'),
    ...texts('SenPlayer'),
  },
  {
    name: 'VidHub',
    setting: 'isVidHubUsed',
    isFor: () => isApple() || isAndroid(),
    file: callback('open-vidhub'),
    ...texts('VidHub'),
  },
  { name: 'Movento', setting: 'isMoventoUsed', isFor: isApple, file: callback('movento'), ...texts('Movento') },
  { name: 'VLC', setting: 'isVlcUsed', isFor: () => true, file: vlcLink, playlist: vlcPlaylist, ...texts('VLC') },
  { name: 'IINA', setting: 'isIinaUsed', isFor: isMacOS, file: iina, playlist: iina, ...texts('IINA') },
]

export const playersOfSystem = () => PLAYERS.filter(({ isFor }) => isFor())

// The players that the user has switched on and that exist for this system
export const chosenPlayers = () => playersOfSystem().filter(({ setting }) => readStored(setting, false))

// Links that open a playlist of the server
export const playlistPlayers = (link: string, base: Base) =>
  chosenPlayers().flatMap(({ name, playlist }) => (playlist ? [{ name, href: playlist(link, base) }] : []))

// Links that open `files` one after another
export const filesPlayers = (hash: string, name: string, files: File[], base: Base) => {
  const link = playlistLink(hash, name, files[0].id)
  return chosenPlayers().flatMap(({ name: player, playlist, files: several }) => {
    const href = playlist?.(link, base) || several?.(hash, files, base)
    return href ? [{ name: player, href }] : []
  })
}

export const PLAY_ACTION = 'playAction'
export const COPY_LINK = 'copy'

// What the button Play does: '' is the player of the page, `COPY_LINK` copies the link of the file, everything
// else is the name of a program.
export const usePlayAction = () => {
  const [action] = useStored<string>(PLAY_ACTION, '')
  return action === COPY_LINK || playersOfSystem().some(({ name }) => name === action) ? action : ''
}

export const openAddress = (address: string) => window.location.assign(address)

export const playOutside = (action: string, link: string, base: Base) => {
  if (action === COPY_LINK) return copyText(externalLink(link, base).toString())
  const player = playersOfSystem().find(({ name }) => name === action)
  if (player) openAddress(player.file(link, base))
  return undefined
}

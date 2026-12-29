const { protocol, hostname, port } = window.location

let torrserverHost = process.env.REACT_APP_SERVER_HOST || `${protocol}//${hostname}${port ? `:${port}` : ''}`

export const torrentsHost = () => `${torrserverHost}/torrents`
export const viewedHost = () => `${torrserverHost}/viewed`
export const cacheHost = () => `${torrserverHost}/cache`
export const torrentUploadHost = () => `${torrserverHost}/torrent/upload`
export const settingsHost = () => `${torrserverHost}/settings`
export const streamHost = () => `${torrserverHost}/stream`
export const shutdownHost = () => `${torrserverHost}/shutdown`
export const echoHost = () => `${torrserverHost}/echo`
export const playlistAllHost = () => `${torrserverHost}/playlistall/all.m3u`
export const playlistTorrHost = () => `${torrserverHost}/stream`
export const torznabSearchHost = () => `${torrserverHost}/torznab/search`
export const searchHost = () => `${torrserverHost}/search`
export const torznabCapsHost = () => `${torrserverHost}/torznab/caps`
export const torznabTestHost = () => `${torrserverHost}/torznab/test`
export const jacredSearchHost = () => `${torrserverHost}/jacred/search`
export const jacredTestHost = () => `${torrserverHost}/jacred/test`
export const tmdbSettingsHost = () => `${torrserverHost}/tmdb/settings`
export const gstSettingsHost = () => `${torrserverHost}/gst/settings`
export const mediaBaseHost = () => `${torrserverHost}/mediabase`
export const wafHost = () => `${torrserverHost}/waf`
export const sslHost = () => `${torrserverHost}/ssl`
export const logsHost = () => `${torrserverHost}/logs`
export const subsHost = (hash, fileId) => `${torrserverHost}/subs/${hash}/${fileId}`
export const mediaInfoHost = (hash, fileId) => `${torrserverHost}/ffp/${hash}/${fileId}`
export const mediaInfoStatusHost = () => `${torrserverHost}/ffp/status`
export const runtimeStatusHost = () => `${torrserverHost}/runtime/status`

// So many megabytes of zeros
export const downloadHost = size => `${torrserverHost}/download/${size}`
export const getTorrServerHost = () => torrserverHost
export const setTorrServerHost = host => {
  torrserverHost = host
}

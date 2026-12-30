import type { Torrent } from './types'

const magnetOf = ({ hash, title, name }: Partial<Torrent>) =>
  `magnet:?xt=urn:btih:${hash}&dn=${encodeURIComponent(title || name || hash || '')}`

export const magnetLink = magnetOf

export const libraryAsMagnets = (torrents: Torrent[]) => torrents.map(magnetOf).join('\n')

// The token of the server has what is known about a torrent in it. Only torrents that run have one.
export const libraryAsTorrs = (torrents: Torrent[]) =>
  torrents
    .filter(({ hash }) => hash)
    .map(torrent => (torrent.torrs_hash ? `torrs://${torrent.torrs_hash.trim()}` : magnetOf(torrent)))
    .join('\n')

export const libraryAsJson = (torrents: Torrent[]) =>
  JSON.stringify(
    torrents.map(({ hash, title, name, category, poster, torrs_hash, torrent_size }) => ({
      hash,
      title,
      name,
      category,
      poster,
      torrs_hash,
      torrent_size,
    })),
    null,
    2,
  )

export interface Entry {
  link: string
  title: string
  category: string
  poster: string
}

// Reads all three formats of the export
export const parseLibrary = (text: string): Entry[] => {
  const tidy = text.trim()
  if (/^[[{]/.test(tidy)) {
    try {
      const parsed = JSON.parse(tidy)
      return (Array.isArray(parsed) ? parsed : [parsed])
        .filter(item => item && (item.hash || item.torrs_hash || item.link))
        .map(item => ({
          link: item.link || (item.torrs_hash ? `torrs://${item.torrs_hash}` : magnetOf(item)),
          title: item.title || item.name || '',
          category: item.category || '',
          poster: item.poster || '',
        }))
    } catch {
      // then there may be links in it
    }
  }
  return tidy
    .split(/\r?\n/)
    .map(line => line.trim())
    .filter(line => /^(?:magnet:|torrs:\/\/|[0-9a-f]{40}$)/i.test(line))
    .map(link => ({ link, title: '', category: '', poster: '' }))
}

export const saveText = (name: string, content: string, type: string) => {
  const address = URL.createObjectURL(new Blob([content], { type: `${type};charset=utf-8` }))
  const link = document.createElement('a')
  link.href = address
  link.download = name
  document.body.appendChild(link)
  link.click()
  link.remove()
  URL.revokeObjectURL(address)
}

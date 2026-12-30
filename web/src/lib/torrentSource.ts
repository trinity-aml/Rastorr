import { readBytes } from './readFile'
import { parseTitle } from './titles'

export const isWebLink = (text: string) => /^https?:\/\//i.test(text)

const BASE32 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'

const fromBase32 = (text: string) => {
  const bits = [...text.toUpperCase()].map(letter => BASE32.indexOf(letter).toString(2).padStart(5, '0')).join('')
  return (bits.match(/.{4}/g) || []).map(four => parseInt(four, 2).toString(16)).join('')
}

const MAGNET = /^magnet:\?/i
const magnetFields = (magnet: string) => new URLSearchParams(magnet.replace(MAGNET, '').split('#')[0])

// The hash of a torrent as the server writes it, or '' if the source does not say it. A magnet link may have several,
// and only one kind of them is known to the server.
export const hashOfSource = (source: string) => {
  const names = MAGNET.test(source) ? magnetFields(source).getAll('xt') : [`urn:btih:${source}`]
  const hash = names.find(name => name.startsWith('urn:btih:'))?.slice('urn:btih:'.length) || ''
  if (/^[0-9a-f]{40}$/i.test(hash)) return hash.toLowerCase()
  return /^[a-z2-7]{32}$/i.test(hash) ? fromBase32(hash) : ''
}

const OTHERS = [/\.torrent$/i, /^https?:\/\//i, /^torrs:\/\//i]

export const isTorrentSource = (text: string) =>
  Boolean(hashOfSource(text)) || OTHERS.some(pattern => pattern.test(text))

type Value = number | Uint8Array | Value[] | Map<string, Value>

const text = (value?: Value) => (ArrayBuffer.isView(value) ? new TextDecoder().decode(value) : '')

// Reads the format of .torrent files. `info` are the bytes that the hash is made of.
const decode = (bytes: Uint8Array) => {
  let place = 0
  let info: Uint8Array | undefined
  const until = (end: string) => {
    const start = place
    while (bytes[place] !== end.charCodeAt(0)) {
      if (place >= bytes.length) throw new Error('This is not a torrent')
      place += 1
    }
    place += 1
    return Number(String.fromCharCode(...bytes.subarray(start, place - 1)))
  }
  const string = () => {
    const length = until(':')
    if (!(length >= 0) || place + length > bytes.length) throw new Error('This is not a torrent')
    place += length
    return bytes.subarray(place - length, place)
  }
  const value = (depth: number): Value => {
    if (depth > 100) throw new Error('This is not a torrent')
    const type = String.fromCharCode(bytes[place])
    if (type === 'i') {
      place += 1
      return until('e')
    }
    if (type !== 'l' && type !== 'd') return string()
    place += 1
    const list: Value[] = []
    const map = new Map<string, Value>()
    while (bytes[place] !== 'e'.charCodeAt(0)) {
      if (type === 'l') list.push(value(depth + 1))
      else {
        const key = text(string())
        const start = place
        map.set(key, value(depth + 1))
        if (depth === 0 && key === 'info') info = bytes.subarray(start, place)
      }
    }
    place += 1
    return type === 'l' ? list : map
  }
  return { root: value(0), info }
}

// Browsers only offer this over HTTPS, and most servers at home have none.
export const sha1 = (bytes: Uint8Array) => {
  const words = new Uint32Array((((bytes.length + 8) >> 6) + 1) * 16)
  bytes.forEach((byte, index) => (words[index >> 2] |= byte << (24 - (index % 4) * 8)))
  words[bytes.length >> 2] |= 0x80 << (24 - (bytes.length % 4) * 8)
  words[words.length - 1] = bytes.length * 8
  words[words.length - 2] = Math.floor(bytes.length / 2 ** 29)

  const turn = (value: number, by: number) => (value << by) | (value >>> (32 - by))
  const hash = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0]
  const w = new Int32Array(80)
  for (let block = 0; block < words.length; block += 16) {
    let [a, b, c, d, e] = hash
    for (let i = 0; i < 80; i += 1) {
      w[i] = i < 16 ? words[block + i] : turn(w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16], 1)
      const [mix, constant] =
        i < 20
          ? [(b & c) | (~b & d), 0x5a827999]
          : i < 40
            ? [b ^ c ^ d, 0x6ed9eba1]
            : i < 60
              ? [(b & c) | (b & d) | (c & d), 0x8f1bbcdc]
              : [b ^ c ^ d, 0xca62c1d6]
      const next = (turn(a, 5) + mix + e + constant + w[i]) | 0
      ;[a, b, c, d, e] = [next, a, turn(b, 30), c, d]
    }
    ;[a, b, c, d, e].forEach((value, index) => (hash[index] = (hash[index] + value) | 0))
  }
  return hash.map(value => (value >>> 0).toString(16).padStart(8, '0')).join('')
}

export interface TorrentInfo {
  name: string
  hash: string
  files: string[]
}

// What a .torrent file says. Throws if it is none.
export const readTorrent = (bytes: Uint8Array): TorrentInfo => {
  const { root, info } = decode(bytes)
  const map = root instanceof Map ? root.get('info') : undefined
  if (!(map instanceof Map) || !info) throw new Error('This is not a torrent')
  const field = (from: Map<string, Value>, name: string) => from.get(`${name}.utf-8`) || from.get(name)
  const files = map.get('files')
  return {
    name: text(field(map, 'name')),
    // torrents of the second version alone have another one
    hash: map.has('pieces') ? sha1(info) : '',
    files: Array.isArray(files)
      ? files.map(file => {
          const path = file instanceof Map ? field(file, 'path') : undefined
          return Array.isArray(path) ? path.map(text).join('/') : ''
        })
      : [text(field(map, 'name'))],
  }
}

export const readTorrentFile = async (file: Blob) => readTorrent(await readBytes(file))

// The name of a source without asking the server, or '' if it cannot be known: a link to another site can only be read if
// that allows it.
export const nameOfSource = async (
  source: string,
  signal?: AbortSignal,
): Promise<Pick<TorrentInfo, 'name' | 'files'>> => {
  const nothing = { name: '', files: [] }
  if (MAGNET.test(source)) return { ...nothing, name: magnetFields(source).get('dn') || '' }
  if (!isWebLink(source)) return nothing
  try {
    const answer = await fetch(source, { signal })
    return answer.ok ? readTorrent(new Uint8Array(await answer.arrayBuffer())) : nothing
  } catch {
    return nothing
  }
}

// The shorter one of what the names of the torrent and of its first file say is right more often.
export const titleOf = ({ name, files }: Pick<TorrentInfo, 'name' | 'files'>) => {
  const title = parseTitle(name).title
  const inside = files.length ? parseTitle(files[0].split('/').pop()).title : ''
  return inside && inside.length < title.length ? inside : title
}

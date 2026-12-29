const configured = import.meta.env.VITE_SERVER_HOST as string | undefined

// The server is where the page is, also in a folder of a proxy
const server = new URL(configured || '.', document.baseURI).href.replace(/\/$/, '')

export const at = (path: string) => `${server}/${path}`

export const urls = {
  torrents: () => at('torrents'),
  upload: () => at('torrent/upload'),
  viewed: () => at('viewed'),
  cache: () => at('cache'),
  settings: () => at('settings'),
  storage: () => at('storage/settings'),
  stream: () => at('stream'),
  playlistAll: () => at('playlistall/all.m3u'),
  shutdown: () => at('shutdown'),
  echo: () => at('echo'),
  torznabSearch: () => at('torznab/search'),
  torznabCaps: () => at('torznab/caps'),
  torznabTest: () => at('torznab/test'),
  rutorSearch: () => at('search'),
  rutorStatus: () => at('rutor/status'),
  jacredSearch: () => at('jacred/search'),
  jacredTest: () => at('jacred/test'),
  tmdb: () => at('tmdb/settings'),
  gst: () => at('gst/settings'),
  gstEcho: () => at('gst/echo'),
  mediaBase: () => at('mediabase'),
  waf: () => at('waf'),
  ssl: (action = '') => at(`ssl${action && `/${action}`}`),
  logs: () => at('logs'),
  subtitles: (hash: string, file: number) => at(`subs/${hash}/${file}`),
  mediaInfo: (hash: string, file: number) => at(`ffp/${hash}/${file}`),
  mediaInfoStatus: () => at('ffp/status'),
  runtime: () => at('runtime/status'),
  stat: () => at('stat'),
  apiDocs: () => at('swagger/'),
  // so many megabytes of zeros
  zeros: (megabytes: number) => at(`download/${megabytes}`),
}

// An answer of the server that is not a success. `message` is what it says, if it says something.
export class ApiError extends Error {
  readonly status: number

  constructor(status: number, message: string) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

const read = async <T>(answer: Response): Promise<T> => {
  const text = await answer.text()
  let body: unknown = text
  try {
    body = text ? JSON.parse(text) : undefined
  } catch {
    // some answers are plain text
  }
  if (answer.ok) return body as T
  const said = (body as { error?: unknown } | undefined)?.error
  throw new ApiError(answer.status, typeof said === 'string' ? said : typeof body === 'string' ? body : '')
}

export const get = async <T>(url: string, params?: Record<string, unknown>, signal?: AbortSignal): Promise<T> => {
  const query = new URLSearchParams()
  Object.entries(params || {}).forEach(([name, value]) => value !== undefined && query.set(name, String(value)))
  const text = query.toString()
  return read<T>(await fetch(text ? `${url}?${text}` : url, { signal }))
}

export const post = async <T>(url: string, body?: unknown, options?: RequestInit): Promise<T> =>
  read<T>(
    await fetch(url, {
      method: 'POST',
      ...(body instanceof FormData
        ? { body }
        : { body: JSON.stringify(body), headers: { 'Content-Type': 'application/json' } }),
      ...options,
    }),
  )

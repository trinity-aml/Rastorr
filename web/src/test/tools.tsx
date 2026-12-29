import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render } from '@testing-library/react'
import type { ReactNode } from 'react'
import { vi } from 'vitest'

import i18n from '~/i18n'
import type { Torrent } from '~/lib/types'

type Answers = Record<string, unknown | ((body: Record<string, unknown>, url: URL) => unknown)>

export interface Request {
  path: string
  query: Record<string, string>
  body: Record<string, unknown>
}

// Answers requests by their path. What is an `Error` is an answer with the status 500, what has no answer is one with
// the status 404. Returns the list of the requests.
export const mockServer = (answers: Answers) => {
  const requests: Request[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (address: string, options?: RequestInit) => {
      const url = new URL(address, window.location.href)
      const body = typeof options?.body === 'string' ? JSON.parse(options.body) : {}
      requests.push({ path: url.pathname, query: Object.fromEntries(url.searchParams), body })
      if (!(url.pathname in answers)) return new Response('', { status: 404 })
      const known = answers[url.pathname]
      const answer = typeof known === 'function' ? await known(body, url) : known
      if (answer instanceof Error) return new Response(JSON.stringify({ error: answer.message }), { status: 500 })
      return new Response(typeof answer === 'string' ? answer : JSON.stringify(answer ?? null))
    }),
  )
  return requests
}

export const newClient = () => new QueryClient({ defaultOptions: { queries: { retry: false } } })

export const show = (element: ReactNode, client = newClient()) =>
  render(element, {
    wrapper: ({ children }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>,
  })

export const userAgents = {
  iPhone:
    'Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 Version/19.0 Mobile Safari/604.1',
  android:
    'Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Mobile Safari/537.36',
  linux: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36',
  windows:
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36',
  tv: 'Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36',
}

export const pretendToBe = (name: keyof typeof userAgents) =>
  vi.spyOn(window.navigator, 'userAgent', 'get').mockReturnValue(userAgents[name])

export const FILM: Torrent = {
  hash: 'f'.repeat(40),
  title: 'Metropolis (1927) 1080p',
  name: 'Metropolis.1927.1080p',
  category: 'movie',
  stat: 5,
  timestamp: 20,
  torrent_size: 1024 ** 3,
  data: JSON.stringify({ TorrServer: { Files: [{ id: 1, path: 'Metropolis.mp4', length: 1024 ** 3 }] } }),
}
export const SERIES: Torrent = {
  hash: 'a'.repeat(40),
  title: 'Pioneer One',
  name: 'Pioneer.One.S01.720p',
  category: 'tv',
  stat: 3,
  timestamp: 10,
  torrent_size: 3 * 1024 ** 3,
  download_speed: 1_000_000,
  upload_speed: 125_000,
  active_peers: 3,
  total_peers: 9,
  connected_seeders: 2,
  file_stats: [1, 2, 3]
    .map(id => ({ id, path: `Pioneer One/Pioneer.One.S01E0${id}.mp4`, length: 1024 ** 3 }))
    .concat({ id: 4, path: 'Pioneer One/readme.txt', length: 100 }),
}

// A server with these two torrents and nothing else
export const usualServer = (answers: Answers = {}) =>
  mockServer({
    '/torrents': ({ action, hash }: Record<string, unknown>) =>
      action === 'get'
        ? [FILM, SERIES].find(torrent => torrent.hash === hash)
        : action === 'list'
          ? [FILM, SERIES]
          : null,
    '/viewed': [],
    '/settings': { CacheSize: 64 * 1024 ** 2, ReaderReadAHead: 95, PreloadCache: 50 },
    '/gst/settings': { built_in: false },
    '/ffp/status': { available: false },
    '/mediabase': {},
    '/cache': null,
    '/echo': 'MatriX.1',
    '/tmdb/settings': {},
    '/runtime/status': {},
    '/rutor/status': {
      enabled: true,
      loading: false,
      torrents: 5,
      complete: true,
      updated: null,
      fallback: false,
      error: '',
    },
    ...answers,
  })

// What a browser can do with films, and jsdom cannot
export const pretendToPlay = () => {
  const video = HTMLMediaElement.prototype
  vi.spyOn(video, 'canPlayType').mockImplementation(type => (/mp4|webm/.test(type) ? 'maybe' : ''))
  vi.spyOn(video, 'load').mockImplementation(() => {})
  const paused = new WeakMap<HTMLMediaElement, boolean>()
  vi.spyOn(video, 'paused', 'get').mockImplementation(function (this: HTMLMediaElement) {
    return paused.get(this) ?? true
  })
  const play = vi.spyOn(video, 'play').mockImplementation(async function (this: HTMLMediaElement) {
    paused.set(this, false)
    this.dispatchEvent(new Event('play'))
    this.dispatchEvent(new Event('playing'))
  })
  const pause = vi.spyOn(video, 'pause').mockImplementation(function (this: HTMLMediaElement) {
    paused.set(this, true)
    this.dispatchEvent(new Event('pause'))
  })
  return { play, pause }
}

export const t = i18n.t.bind(i18n)
// A name with something after it
export const named = (text: string) => new RegExp(text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'))
export const actions = (requests: Request[], path: string) =>
  requests.filter(request => request.path === path && request.body.action !== 'list').map(({ body }) => body)

export const pretendToCopy = () => {
  const writeText = vi.fn(async (text: string) => void text)
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
  return writeText
}

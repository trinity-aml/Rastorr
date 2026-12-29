import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render } from '@testing-library/react'
import type { ReactNode } from 'react'
import { vi } from 'vitest'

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

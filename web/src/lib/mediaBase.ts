import { useQuery } from '@tanstack/react-query'

import { get, urls } from './api'

// The server decides which scheme://host:port other programs should use. It differs from that of the page
// with a self-signed certificate, which players reject. Certificates change without a restart.
export const useMediaBase = () =>
  useQuery({
    queryKey: ['mediaBase'],
    queryFn: async () => (await get<{ base?: string }>(urls.mediaBase())).base || null,
    staleTime: 30_000,
    retry: 1,
  }).data ?? null

// The absolute address of a file for other programs. The player of the page keeps the original one.
export const externalLink = (link: string, base?: string | null) => {
  const url = new URL(link, window.location.href)
  if (!base) return url
  try {
    const target = new URL(base)
    url.protocol = target.protocol
    url.hostname = target.hostname
    // a host without a port would keep the old one
    url.port = target.port
  } catch {
    // then the original one has to do
  }
  return url
}

import { useQuery } from '@tanstack/react-query'

import { get, urls } from '~/lib/api'
import type { Torrent } from '~/lib/types'

// The answer of `/runtime/status`
export interface Runtime {
  dlna_enabled?: boolean
  bonjour_enabled?: boolean
  webdav_enabled?: boolean
  fuse_enabled?: boolean
  friendly_name?: string
  shutdown_enabled?: boolean
  // the ports are 0 if they are not open
  network?: {
    http_port?: number
    https_port?: number
    peers_port?: number
    local_ips?: string[] | null
    public_ips?: string[] | null
  }
  bt?: {
    torrents?: (Torrent & { stat_string?: string; loaded_size?: number })[]
    torrent_count?: number
    active_streams?: number
    loaded_size?: number
    total_size?: number
    active_peers?: number
    total_peers?: number
    connected_seeders?: number
    download_speed?: number
    upload_speed?: number
    listen_port?: number
    raw_stat?: string
  }
}

export const useRuntime = () =>
  useQuery({
    queryKey: ['runtime'],
    queryFn: ({ signal }) => get<Runtime>(urls.runtime(), undefined, signal),
    refetchInterval: 2000,
    retry: 1,
  }).data

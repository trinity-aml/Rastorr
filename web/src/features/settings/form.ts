import { useCallback, useMemo } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { post, urls } from '~/lib/api'
import { RUTOR } from '~/lib/rutor'
import { forgetTmdb } from '~/lib/tmdb'
import { loadSettings, SETTINGS, useSettings } from '~/lib/torrents'
import type { Settings } from '~/lib/types'
import { POSTERS } from '~/features/add/usePosters'
import { createStore } from '~/ui/store'
import { toast } from '~/ui/toast'

export type Values = Record<string, unknown>

const MEGABYTE = 1024 * 1024
export const toMegabytes = (bytes: unknown) => Math.round((Number(bytes) || 0) / MEGABYTE)
export const toBytes = (megabytes: number) => megabytes * MEGABYTE

export const DEFAULTS: Values = {
  CacheSize: toBytes(64),
  ReaderReadAHead: 95,
  PreloadCache: 50,
  PreloadOnPlay: false,
  UseDisk: false,
  TorrentsSavePath: '',
  RemoveCacheOnDrop: false,
  ForceEncrypt: false,
  RetrackersMode: 1,
  TrackersListURL: '',
  DefaultTrackers: `http://retracker.local/announce
http://bt4.t-ru.org/ann?magnet
http://retracker.mgts.by:80/announce
http://tracker.city9x.com:2710/announce
http://tracker.electro-torrent.pl:80/announce
http://tracker.internetwarriors.net:1337/announce
http://tracker2.itzmx.com:6961/announce
udp://opentor.org:2710
udp://public.popcorn-tracker.org:6969/announce
udp://tracker.opentrackr.org:1337/announce
http://bt.svao-ix.ru/announce
udp://explodie.org:6969/announce
wss://tracker.btorrent.xyz
wss://tracker.openwebtorrent.com`,
  TorrentDisconnectTimeout: 30,
  EnableDebug: false,
  EnableDLNA: false,
  EnableBonjour: true,
  FriendlyName: '',
  EnableRutorSearch: false,
  RutorListURL: '',
  EnableJacRedSearch: false,
  JacRedUrl: '',
  JacRedKey: '',
  EnableIPv6: false,
  DisableTCP: false,
  DisableUTP: false,
  DisableUPNP: false,
  DisableDHT: false,
  DisablePEX: false,
  DisableUpload: false,
  EnableLPD: true,
  LPDIPv6: false,
  DownloadRateLimit: 0,
  UploadRateLimit: 0,
  ConnectionsLimit: 50,
  HalfOpenLimit: 500,
  PeersListenPort: 0,
  ResponsiveMode: true,
  MergeAllM3U: false,
  SslPort: 0,
  SslCert: '',
  SslKey: '',
  ShowFSActiveTorr: true,
  StoreSettingsInJson: true,
  TrackTimecode: false,
}

// `TMDBSettings.APIKey` is a field of a field
export const valueOf = (values: Values, name: string) =>
  name.split('.').reduce<unknown>((value, part) => (value as Values | undefined)?.[part], values)

export const changeOf = (values: Values, name: string, value: unknown): Values => {
  const [first, second] = name.split('.')
  return second ? { [first]: { ...(values[first] as Values | undefined), [second]: value } } : { [first]: value }
}

// What was changed and not saved yet. It stays when another view is opened.
export const changed = createStore<Values>({})

const isSame = (a: unknown, b: unknown) => JSON.stringify(a ?? '') === JSON.stringify(b ?? '')

export interface Form {
  values: Values
  change: (changes: Values) => void
}

export const useForm = () => {
  const { t } = useTranslation()
  const client = useQueryClient()
  const known = useSettings()
  const changes = changed.use()
  const values = useMemo(() => ({ ...known, ...changes }), [known, changes])

  const change = useCallback(
    (more: Values) => {
      const all = { ...changed.get(), ...more }
      changed.set(Object.fromEntries(Object.entries(all).filter(([name, value]) => !isSame(value, known?.[name]))))
    },
    [known],
  )

  const save = async () => {
    try {
      // Others may have changed something meanwhile, also the parts of this page with a button of their own
      const now = await loadSettings()
      const sets: Settings = { ...now, ...changed.get() }
      await post(urls.settings(), { action: 'set', sets })
      changed.set({})
      forgetTmdb()
      await Promise.all([
        client.invalidateQueries({ queryKey: SETTINGS }),
        client.invalidateQueries({ queryKey: POSTERS }),
        client.invalidateQueries({ queryKey: RUTOR }),
      ])
      toast(t('Saved'))
    } catch (error) {
      toast((error as Error).message || t('ActionFailed'))
    }
  }

  return { isLoaded: Boolean(known), values, change, save, hasChanges: Object.keys(changes).length > 0 }
}

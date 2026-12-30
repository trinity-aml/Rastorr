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

// Only this field is changed then: somebody else may have changed those next to it.
const withChanges = (values: Values, changes: Values) =>
  Object.entries(changes).reduce<Values>((all, [name, value]) => {
    const [first, second] = name.split('.')
    return { ...all, [first]: second ? { ...(all[first] as Values | undefined), [second]: value } : value }
  }, values)

// What was changed and not saved yet, by the names of the fields. It stays when another view is opened.
export const changed = createStore<Values>({})
const saving = createStore(false)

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
  const isSaving = saving.use()
  const values = useMemo(() => withChanges(known || {}, changes), [known, changes])

  const change = useCallback(
    (more: Values) => {
      const all = { ...changed.get(), ...more }
      const isChanged = ([name, value]: [string, unknown]) => !isSame(value, valueOf(known || {}, name))
      changed.set(Object.fromEntries(Object.entries(all).filter(isChanged)))
    },
    [known],
  )

  const save = async () => {
    const sent = changed.get()
    saving.set(true)
    try {
      // Others may have changed something meanwhile, also the parts of this page with a button of their own
      const now = await loadSettings()
      const sets: Settings = { ...now, ...withChanges(now, sent) }
      await post(urls.settings(), { action: 'set', sets })
      // What was changed since then is not saved, also if it was only taken back.
      const takenBack = Object.keys(sent).filter(name => !(name in changed.get()))
      const later = Object.entries(changed.get()).filter(
        ([name, value]) => !(name in sent) || !isSame(value, sent[name]),
      )
      client.setQueryData(SETTINGS, sets)
      changed.set(Object.fromEntries([...takenBack.map(name => [name, valueOf(known || {}, name)]), ...later]))
      forgetTmdb()
      await Promise.all([
        client.invalidateQueries({ queryKey: SETTINGS }),
        client.invalidateQueries({ queryKey: POSTERS }),
        client.invalidateQueries({ queryKey: RUTOR }),
      ])
      toast(t('Saved'))
    } catch (error) {
      toast((error as Error).message || t('ActionFailed'))
    } finally {
      saving.set(false)
    }
  }

  return { isLoaded: Boolean(known), values, change, save, isSaving, hasChanges: Object.keys(changes).length > 0 }
}

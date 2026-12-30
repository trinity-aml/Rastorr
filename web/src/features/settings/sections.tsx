import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { playersOfSystem } from '~/lib/players'
import { Access } from './Access'
import { Look, Players } from './Browser'
import { toBytes, toMegabytes, type Form, type Values } from './form'
import { GST_TEXTS, GStreamer } from './GStreamer'
import { Https } from './Https'
import { JacRed, Rutor, Torznab } from './SearchSources'
import type { Item } from './Setting'
import { Storage } from './Storage'

// Settings with a look of their own. `texts` are the keys that the search looks through.
interface Part {
  kind: 'part'
  name: string
  texts: () => string[]
  isPro?: boolean
  view: (form: Form) => ReactNode
}

export interface Section {
  id: string
  name: string
  isPro?: boolean
  // only if the server has it
  needs?: 'ssl' | 'gstreamer'
  items: (Item | Part)[]
}

const cacheOf = (values: Values) => toMegabytes(values.CacheSize)
const share = (percent: number, values: Values) => Math.round((cacheOf(values) / 100) * percent)

// What of the cache lies before and after the picture that is shown
const CacheParts = ({ values }: { values: Values }) => {
  const { t } = useTranslation()
  const ahead = Number(values.ReaderReadAHead) || 0
  return (
    <div className='cache-parts'>
      <div className='cache-bar' aria-hidden='true'>
        <div style={{ width: `${100 - ahead}%` }} />
        <div style={{ width: `${ahead}%` }} />
      </div>
      <p>
        <i className='cache-dot cache-before' />
        <b>
          {100 - ahead}% · {share(100 - ahead, values)} {t('MB')}
        </b>{' '}
        {t('SettingsDialog.CacheBeforeReaderDesc')}
      </p>
      <p>
        <i className='cache-dot' />
        <b>
          {ahead}% · {share(ahead, values)} {t('MB')}
        </b>{' '}
        {t('SettingsDialog.CacheAfterReaderDesc')}
      </p>
    </div>
  )
}

const toggle = (name: string, label: string, hint?: string, more?: Partial<Item>) =>
  ({ kind: 'switch', name, label, hint, ...more }) as Item
const own = (name: string, more?: Partial<Item>) =>
  toggle(name, `SettingsDialog.${name}`, `SettingsDialog.${name}Hint`, more)
// the server keeps it the other way round
const not = (name: string, label: string, more?: Partial<Item>) =>
  toggle(name, label, `SettingsDialog.${name}Hint`, { isInverse: true, ...more } as Partial<Item>)

const usesDisk = (values: Values) => Boolean(values.UseDisk)

export const SECTIONS: Section[] = [
  {
    id: 'cache',
    name: 'Cache',
    items: [
      { kind: 'part', name: 'CacheParts', texts: () => [], view: form => <CacheParts values={form.values} /> },
      {
        kind: 'range',
        name: 'CacheSize',
        label: 'SettingsDialog.CacheSize',
        min: 32,
        max: 1024,
        step: 4,
        most: 999_999,
        read: toMegabytes,
        write: toBytes,
        describe: (value, _, t) => `${value} ${t('MB')}`,
      },
      {
        kind: 'range',
        name: 'ReaderReadAHead',
        label: 'SettingsDialog.ReaderReadAHead',
        min: 5,
        max: 100,
        describe: (value, values, t) => `${value}% (${share(value, values)} ${t('MB')})`,
      },
      {
        kind: 'range',
        name: 'PreloadCache',
        label: 'SettingsDialog.PreloadCache',
        min: 0,
        max: 100,
        describe: (value, values, t) => `${value}% (${share(value, values)} ${t('MB')})`,
      },
      toggle('PreloadOnPlay', 'PreloadOnPlay', 'PreloadOnPlayHint'),
      {
        kind: 'choice',
        name: 'UseDisk',
        label: 'SettingsDialog.CacheStorageLocation',
        hint: 'SettingsDialog.UseDiskDesc',
        options: [
          { value: false, label: 'SettingsDialog.RAM' },
          { value: true, label: 'SettingsDialog.Disk' },
        ],
      },
      { kind: 'text', name: 'TorrentsSavePath', label: 'SettingsDialog.TorrentsSavePath', isShown: usesDisk },
      toggle('RemoveCacheOnDrop', 'SettingsDialog.RemoveCacheOnDrop', 'SettingsDialog.RemoveCacheOnDropDesc', {
        isShown: usesDisk,
      }),
      own('ResponsiveMode', { isPro: true }),
      {
        kind: 'number',
        name: 'TorrentDisconnectTimeout',
        label: 'SettingsDialog.TorrentDisconnectTimeout',
        unit: 'Seconds',
        isPro: true,
      },
    ],
  },
  {
    id: 'network',
    name: 'Settings.Network',
    isPro: true,
    items: [
      {
        kind: 'number',
        name: 'ConnectionsLimit',
        label: 'SettingsDialog.ConnectionsLimit',
        hint: 'SettingsDialog.ConnectionsLimitHint',
      },
      {
        kind: 'number',
        name: 'HalfOpenLimit',
        label: 'HalfOpenLimit',
        hint: 'HalfOpenLimitHint',
      },
      {
        kind: 'number',
        name: 'DownloadRateLimit',
        label: 'SettingsDialog.DownloadRateLimit',
        hint: 'Settings.NoLimit',
        unit: 'Kilobytes',
      },
      toggle('DisableUpload', 'SettingsDialog.Upload', 'SettingsDialog.UploadHint', {
        isInverse: true,
      } as Partial<Item>),
      {
        kind: 'number',
        name: 'UploadRateLimit',
        label: 'SettingsDialog.UploadRateLimit',
        hint: 'Settings.NoLimit',
        unit: 'Kilobytes',
      },
      {
        kind: 'number',
        name: 'PeersListenPort',
        label: 'SettingsDialog.PeersListenPort',
        hint: 'SettingsDialog.PeersListenPortHint',
        max: 65_535,
      },
      not('DisableUPNP', 'UPnP (Universal Plug and Play)'),
      not('DisableDHT', 'SettingsDialog.DHT'),
      not('DisablePEX', 'PEX (Peer Exchange)'),
      // nothing can be downloaded without both
      not('DisableTCP', 'TCP (Transmission Control Protocol)', {
        isDisabled: ({ DisableTCP, DisableUTP }) => Boolean(DisableUTP && !DisableTCP),
      }),
      not('DisableUTP', 'μTP (Micro Transport Protocol)', {
        isDisabled: ({ DisableTCP, DisableUTP }) => Boolean(DisableTCP && !DisableUTP),
      }),
      toggle('EnableIPv6', 'IPv6', 'SettingsDialog.EnableIPv6Hint'),
      own('ForceEncrypt'),
      toggle('EnableLPD', 'LPD (Local Peer Discovery)', 'SettingsDialog.EnableLPDHint'),
      toggle('LPDIPv6', 'LPD IPv6', 'SettingsDialog.EnableLPDIPv6Hint', { isDisabled: values => !values.EnableLPD }),
    ],
  },
  {
    id: 'trackers',
    name: 'Settings.Trackers',
    isPro: true,
    items: [
      {
        kind: 'choice',
        name: 'RetrackersMode',
        label: 'SettingsDialog.RetrackersMode',
        hint: 'SettingsDialog.RetrackersModeHint',
        options: ['DontAdd', 'Add', 'Remove', 'Replace'].map((name, value) => ({
          value,
          label: `SettingsDialog.${name}Retrackers`,
        })),
      },
      {
        kind: 'text',
        name: 'TrackersListURL',
        type: 'url',
        label: 'SettingsDialog.TrackersListURL',
        hint: 'SettingsDialog.TrackersListURLHint',
      },
      {
        kind: 'text',
        name: 'DefaultTrackers',
        rows: 8,
        label: 'SettingsDialog.DefaultTrackers',
        hint: 'SettingsDialog.DefaultTrackersHint',
      },
    ],
  },
  {
    id: 'search',
    name: 'Search',
    items: [
      {
        kind: 'part',
        name: 'Rutor',
        texts: () => [
          'SettingsDialog.EnableRutorSearch',
          'SettingsDialog.EnableRutorSearchHint',
          'RutorListURL',
          'RutorListURLHint',
        ],
        view: form => <Rutor form={form} />,
      },
      {
        kind: 'part',
        name: 'Torznab',
        texts: () => ['Torznab.EnableTorznabSearch', 'Torznab.EnableSearchViaTorznab', 'Torznab.TorznabHostURL'],
        view: form => <Torznab form={form} />,
      },
      {
        kind: 'part',
        name: 'JacRed',
        texts: () => ['JacRed.EnableJacRedSearch', 'JacRed.EnableSearchViaJacRed', 'JacRed.JacRedHostURL'],
        view: form => <JacRed form={form} />,
      },
    ],
  },
  {
    id: 'players',
    name: 'Settings.Players',
    items: [
      {
        kind: 'part',
        name: 'Players',
        texts: () => [
          'SettingsDialog.PlayAction',
          'SettingsDialog.ShowQuickVLCButton',
          ...playersOfSystem().map(({ label }) => label),
        ],
        view: () => <Players />,
      },
      own('TrackTimecode', { isPro: true }),
      own('MergeAllM3U', { isPro: true }),
      ...['APIKey', 'APIURL', 'ImageURL', 'ImageURLRu'].map((name): Item => ({
        kind: 'text',
        name: `TMDBSettings.${name}`,
        label: `TMDB.${name}`,
        hint: `TMDB.${name}Hint`,
      })),
    ],
  },
  {
    id: 'home',
    name: 'Settings.HomeNetwork',
    isPro: true,
    items: [
      toggle('EnableDLNA', 'SettingsDialog.DLNA'),
      toggle('EnableBonjour', 'SettingsDialog.Bonjour', 'SettingsDialog.BonjourHint'),
      {
        kind: 'text',
        name: 'FriendlyName',
        label: 'SettingsDialog.FriendlyName',
        hint: 'SettingsDialog.FriendlyNameHint',
      },
      own('ShowFSActiveTorr'),
    ],
  },
  {
    id: 'access',
    name: 'Settings.Access',
    items: [
      {
        kind: 'part',
        name: 'Access',
        texts: () => ['WAF.Title', 'WAF.Subtitle', 'WAF.Whitelist', 'WAF.Blacklist', 'WAF.ReferersSection'],
        view: () => <Access />,
      },
    ],
  },
  {
    id: 'https',
    name: 'HTTPS',
    isPro: true,
    needs: 'ssl',
    items: [
      {
        kind: 'part',
        name: 'Https',
        texts: () => ['HTTPS', 'HTTPSSettings.Certificate', 'HTTPSSettings.Upload', 'HTTPSSettings.KeyPath'],
        view: () => <Https />,
      },
    ],
  },
  {
    id: 'gstreamer',
    name: 'GStreamer.Settings',
    isPro: true,
    needs: 'gstreamer',
    items: [{ kind: 'part', name: 'GStreamer', texts: () => GST_TEXTS, view: () => <GStreamer /> }],
  },
  {
    id: 'system',
    name: 'Settings.System',
    isPro: true,
    items: [
      own('EnableDebug'),
      {
        kind: 'part',
        name: 'Storage',
        texts: () => [
          'SettingsDialog.StorageConfiguration',
          'SettingsDialog.SettingsStorage',
          'SettingsDialog.ViewedHistoryStorage',
        ],
        view: () => <Storage />,
      },
    ],
  },
  {
    id: 'look',
    name: 'Settings.Look',
    items: [{ kind: 'part', name: 'Look', texts: () => ['Theme', 'Language'], view: () => <Look /> }],
  },
]

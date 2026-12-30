import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import i18n from '~/i18n'
import { named, pretendToBe, show, t, usualServer } from '~/test/tools'
import { Toasts } from '~/ui/toast'
import { changedLists } from './Access'
import { changed, DEFAULTS } from './form'
import { SettingsPage } from './SettingsPage'

const KNOWN = {
  ...DEFAULTS,
  // a field that the page knows nothing about
  Unknown: 7,
  ConnectionsLimit: 25,
  TMDBSettings: { APIKey: '', APIURL: 'https://api', ImageURL: '', ImageURLRu: '' },
}

const saved = (requests: ReturnType<typeof usualServer>) =>
  requests.filter(({ path, body }) => path === '/settings' && body.action === 'set').map(({ body }) => body.sets)

const open = (section: string, isPro = true, answers = {}) => {
  localStorage.setItem('isProMode', String(isPro))
  const requests = usualServer({ '/settings': KNOWN, '/waf': {}, ...answers })
  const view = show(
    <>
      <SettingsPage section={section} />
      <Toasts />
    </>,
  )
  return { ...view, requests }
}
const save = () => userEvent.click(screen.getByRole('button', { name: t('Save') }))
const toggle = async (name: string) => userEvent.click(await screen.findByRole('switch', { name: new RegExp(name) }))
const region = (name: string) => screen.findByRole('region', { name })

afterEach(() => {
  cleanup()
  changed.set({})
  changedLists.set({})
  vi.restoreAllMocks()
})

test('only what was changed is saved, with everything else as the server has it now', async () => {
  let now: object = KNOWN
  const { requests } = open('network', true, {
    '/settings': ({ action }: { action: string }) => (action === 'get' ? now : {}),
  })
  await toggle(t('SettingsDialog.ForceEncrypt'))
  // somebody else was here meanwhile
  now = { ...KNOWN, ConnectionsLimit: 99 }
  await save()
  expect(await screen.findByText(t('Saved'))).toBeTruthy()
  expect(saved(requests)).toEqual([{ ...KNOWN, ConnectionsLimit: 99, ForceEncrypt: true }])
  await waitFor(() => expect(screen.queryByText(t('Settings.Unsaved'))).toBeNull())
})

test('what is changed while the settings are being saved is not lost', async () => {
  let known: object = KNOWN
  let finish = () => {}
  open('network', true, {
    '/settings': async ({ action, sets }: { action: string; sets: object }) => {
      if (action === 'get') return known
      await new Promise<void>(resolve => (finish = resolve))
      known = sets
      return {}
    },
  })
  await toggle(t('SettingsDialog.ForceEncrypt'))
  await toggle('PEX')
  await save()
  // one is taken back, and another is new
  await toggle(t('SettingsDialog.ForceEncrypt'))
  await toggle('DHT')
  await act(async () => finish())
  await waitFor(() => expect(changed.get()).not.toHaveProperty('DisablePEX'))
  expect(known).toMatchObject({ ForceEncrypt: true, DisablePEX: true })
  expect(changed.get()).toEqual({ ForceEncrypt: false, DisableDHT: true })
})

test('changes stay in other sections, and can be given up', async () => {
  const { unmount, requests } = open('network')
  await toggle(t('SettingsDialog.ForceEncrypt'))
  unmount()
  show(<SettingsPage section='cache' />)
  expect(await screen.findByText(t('Settings.Unsaved'))).toBeTruthy()
  await userEvent.click(screen.getByRole('button', { name: t('Cancel') }))
  expect(screen.queryByText(t('Settings.Unsaved'))).toBeNull()
  expect(saved(requests)).toEqual([])
})

test('a change that is taken back is none', async () => {
  open('network')
  await toggle(t('SettingsDialog.ForceEncrypt'))
  expect(screen.getByText(t('Settings.Unsaved'))).toBeTruthy()
  await toggle(t('SettingsDialog.ForceEncrypt'))
  expect(screen.queryByText(t('Settings.Unsaved'))).toBeNull()
})

test('says what the server does not like', async () => {
  open('network', true, {
    '/settings': ({ action }: { action: string }) => (action === 'get' ? KNOWN : new Error('read-only')),
  })
  await toggle(t('SettingsDialog.ForceEncrypt'))
  await save()
  expect(await screen.findByText('read-only')).toBeTruthy()
  expect(screen.getByText(t('Settings.Unsaved'))).toBeTruthy()
})

test('the cache: sizes in megabytes and shares, on the disk only if that is chosen', async () => {
  const { requests } = open('cache')
  const box = within(await region(t('Cache')))
  const size = box.getByRole('slider', { name: t('SettingsDialog.CacheSize') })
  expect(size.getAttribute('aria-valuetext')).toBe(`64 ${t('MB')}`)
  fireEvent.change(size, { target: { value: '200' } })
  // more than the slider has can be typed in
  const typed = box.getByRole('textbox', { name: t('SettingsDialog.CacheSize') })
  fireEvent.change(typed, { target: { value: '4096' } })
  fireEvent.blur(typed)
  expect(box.getByText(`95% (3891 ${t('MB')})`)).toBeTruthy()
  expect(box.queryByLabelText(t('SettingsDialog.TorrentsSavePath'))).toBeNull()
  await userEvent.selectOptions(
    box.getByLabelText(new RegExp(t('SettingsDialog.CacheStorageLocation'))),
    t('SettingsDialog.Disk'),
  )
  fireEvent.change(box.getByLabelText(t('SettingsDialog.TorrentsSavePath')), { target: { value: '/cache' } })
  await save()
  await waitFor(() => expect(saved(requests)).toHaveLength(1))
  expect(saved(requests)[0]).toMatchObject({ CacheSize: 4096 * 1024 ** 2, UseDisk: true, TorrentsSavePath: '/cache' })
})

test('all of the cache may lie ahead of the picture', async () => {
  const { requests } = open('cache')
  const box = within(await region(t('Cache')))
  const ahead = box.getByRole<HTMLInputElement>('slider', { name: t('SettingsDialog.ReaderReadAHead') })
  expect([ahead.min, ahead.max]).toEqual(['5', '100'])
  fireEvent.change(ahead, { target: { value: '100' } })
  expect(box.getByText(`0% · 0 ${t('MB')}`)).toBeTruthy()
  await save()
  await waitFor(() => expect(saved(requests)).toHaveLength(1))
  expect(saved(requests)[0]).toMatchObject({ ReaderReadAHead: 100 })
})

test('players do not wait for the buffer unless that is chosen', async () => {
  const { requests } = open('cache')
  const wait = await screen.findByRole<HTMLInputElement>('switch', { name: named(t('PreloadOnPlay')) })
  expect(wait.checked).toBe(false)
  await toggle(t('PreloadOnPlay'))
  await save()
  await waitFor(() => expect(saved(requests)).toHaveLength(1))
  expect(saved(requests)[0]).toMatchObject({ PreloadOnPlay: true, PreloadCache: 50 })
})

test('what the server keeps the other way round is shown as it is meant', async () => {
  const { requests } = open('network')
  const dht = await screen.findByRole('switch', { name: named(t('SettingsDialog.DHT')) })
  expect(dht.getAttribute('aria-checked') ?? String((dht as HTMLInputElement).checked)).toBe('true')
  await userEvent.click(dht)
  // without one of them nothing could be downloaded
  await toggle('TCP')
  expect(screen.getByRole<HTMLInputElement>('switch', { name: /^μTP/ }).disabled).toBe(true)
  await save()
  await waitFor(() =>
    expect(saved(requests)[0]).toMatchObject({ DisableDHT: true, DisableTCP: true, DisableUTP: false }),
  )
})

test('a number is kept inside of what is possible', async () => {
  const { requests } = open('network')
  const port = await screen.findByLabelText(new RegExp(t('SettingsDialog.PeersListenPort')))
  fireEvent.change(port, { target: { value: '99999' } })
  fireEvent.blur(port)
  expect((port as HTMLInputElement).value).toBe('65535')
  fireEvent.change(port, { target: { value: 'port' } })
  fireEvent.blur(port)
  expect((port as HTMLInputElement).value).toBe('65535')
  await save()
  await waitFor(() => expect(saved(requests)[0]).toMatchObject({ PeersListenPort: 65535 }))
})

test('the key of TMDB is a field of a field', async () => {
  const { requests } = open('players', false)
  fireEvent.change(await screen.findByLabelText(new RegExp(t('TMDB.APIKey'))), { target: { value: 'secret' } })
  await save()
  await waitFor(() => expect(saved(requests)).toHaveLength(1))
  expect(saved(requests)[0]).toMatchObject({ TMDBSettings: { APIKey: 'secret', APIURL: 'https://api' } })
})

test('the other fields of TMDB stay as somebody else has left them', async () => {
  let now: object = KNOWN
  const { requests } = open('players', true, {
    '/settings': ({ action }: { action: string }) => (action === 'get' ? now : {}),
  })
  fireEvent.change(await screen.findByLabelText(new RegExp(t('TMDB.APIKey'))), { target: { value: 'k' } })
  now = { ...KNOWN, TMDBSettings: { ...KNOWN.TMDBSettings, ImageURL: 'https://new' } }
  await save()
  await waitFor(() => expect(saved(requests)).toHaveLength(1))
  expect(saved(requests)[0]).toMatchObject({
    TMDBSettings: { APIKey: 'k', APIURL: 'https://api', ImageURL: 'https://new' },
  })
})

test('the PRO mode shows more, and the search finds everything', async () => {
  open('cache', false)
  const sections = () =>
    within(screen.getByRole('navigation'))
      .getAllByRole('link')
      .map(({ textContent }) => textContent)
  await region(t('Cache'))
  expect(sections()).not.toContain(t('Settings.Network'))
  await userEvent.type(screen.getByLabelText(t('Settings.Find')), 'dht')
  expect(await screen.findByRole('switch', { name: named(t('SettingsDialog.DHT')) })).toBeTruthy()
  await userEvent.clear(screen.getByLabelText(t('Settings.Find')))
  await toggle(t('SettingsDialog.ProMode'))
  expect(sections()).toContain(t('Settings.Network'))
  // these need something of the server
  expect(sections()).not.toContain('HTTPS')
  expect(sections()).not.toContain(t('GStreamer.Settings'))
  await userEvent.type(screen.getByLabelText(t('Settings.Find')), 'qwertz')
  expect(screen.getByText(t('NothingFound'))).toBeTruthy()
})

test('back to the usual settings, once they are saved', async () => {
  const { requests } = open('cache')
  await userEvent.click(await screen.findByRole('button', { name: t('SettingsDialog.ResetToDefault') }))
  expect(saved(requests)).toEqual([])
  await save()
  await waitFor(() => expect(saved(requests)).toEqual([{ ...KNOWN, ConnectionsLimit: 50 }]))
})

test('trackers for the search: add, test, remove', async () => {
  const { requests } = open('search', true, {
    '/torznab/test': ({ key }: { key: string }) =>
      key === 'right' ? { success: true } : { success: false, error: 'wrong key' },
  })
  await toggle(t('Torznab.EnableTorznabSearch'))
  const type = (name: string, value: string) =>
    fireEvent.change(screen.getByLabelText(new RegExp(name)), { target: { value } })
  const add = () => screen.getByRole<HTMLButtonElement>('button', { name: t('Torznab.AddServer') })
  expect(add().disabled).toBe(true)
  type(t('Torznab.TorznabHostURL'), 'http://one')
  type(t('Torznab.APIKey'), 'no')
  const test = screen.getAllByRole('button', { name: t('Torznab.Test') })[0]
  await userEvent.click(test)
  expect(await screen.findByText('wrong key')).toBeTruthy()
  type(t('Torznab.APIKey'), 'right')
  await userEvent.click(screen.getAllByRole('button', { name: t('Torznab.Test') })[0])
  expect(await screen.findByText(t('Torznab.ConnectionSuccessful'))).toBeTruthy()
  await userEvent.click(add())
  type(t('Torznab.TorznabHostURL'), 'http://two')
  type(t('Torznab.APIKey'), 'key')
  await userEvent.click(add())
  await userEvent.click(screen.getByRole('button', { name: `http://one: ${t('Delete')}` }))
  await save()
  await waitFor(() => expect(saved(requests)).toHaveLength(1))
  expect(saved(requests)[0]).toMatchObject({
    EnableTorznabSearch: true,
    TorznabUrls: [{ Host: 'http://two', Key: 'key' }],
  })
})

test('the list of RuTor has an address, and it is told how it gets on', async () => {
  let status: object = { enabled: true, loading: true, torrents: 0, complete: false, updated: null, error: '' }
  let sets: object = KNOWN
  const { requests } = open('search', false, {
    '/settings': (body: { action: string; sets: object }) => (body.action === 'set' ? void (sets = body.sets) : sets),
    '/rutor/status': () => status,
  })
  await toggle(t('SettingsDialog.EnableRutorSearch'))
  // nothing is known of what is not saved
  expect(requests.some(({ path }) => path === '/rutor/status')).toBe(false)
  // the field shows an example, not where the list really comes from
  const address = screen.getByLabelText<HTMLInputElement>(new RegExp(t('RutorListURL')))
  expect(address.placeholder).toBe('http://yourrutorbase.com/rutor.ls')
  fireEvent.change(address, { target: { value: 'host/rutor.ls/' } })
  await save()
  await waitFor(() =>
    expect(saved(requests)[0]).toMatchObject({ EnableRutorSearch: true, RutorListURL: 'host/rutor.ls/' }),
  )
  expect(await screen.findByText(t('RutorLoading'))).toBeTruthy()
  status = { ...status, loading: false, torrents: 5, updated: '2026-12-29T10:00:00Z', error: '404 Not Found' }
  expect(await screen.findByText(/2026|26/, {}, { timeout: 4000 })).toBeTruthy()
  expect(screen.getByText(t('RutorDamaged'))).toBeTruthy()
  expect(screen.getByText(t('RutorNotUpdated', { error: '404 Not Found' }))).toBeTruthy()
})

test('it is told if the address of the list does not work and another one is used', async () => {
  const status = {
    enabled: true,
    loading: false,
    torrents: 5,
    complete: true,
    updated: null,
    fallback: true,
    error: 'timeout',
  }
  open('search', false, { '/settings': { ...KNOWN, EnableRutorSearch: true }, '/rutor/status': status })
  expect(await screen.findByText(t('RutorFallback', { error: 'timeout' }))).toBeTruthy()
  expect(screen.queryByText(t('RutorNotUpdated', { error: 'timeout' }))).toBeNull()
})

test('JacRed has an address and a test of its own', async () => {
  const { requests } = open('search', true, { '/jacred/test': { success: true } })
  await toggle(t('JacRed.EnableJacRedSearch'))
  fireEvent.change(screen.getByLabelText(t('JacRed.JacRedHostURL')), { target: { value: 'http://jac' } })
  await userEvent.click(screen.getByRole('button', { name: t('Torznab.Test') }))
  expect(await screen.findByText(t('Torznab.ConnectionSuccessful'))).toBeTruthy()
  expect(requests.find(({ path }) => path === '/jacred/test')?.body).toEqual({ host: 'http://jac', key: '' })
})

test('players and the button Play are kept by the browser', async () => {
  pretendToBe('linux')
  const { requests } = open('players', false)
  const action = await screen.findByLabelText(new RegExp(t('SettingsDialog.PlayAction')))
  expect(
    within(action)
      .getAllByRole('option')
      .map(({ textContent }) => textContent),
  ).toEqual([t('SettingsDialog.PlayActionPage'), 'VLC', t('CopyLink')])
  await userEvent.selectOptions(action, 'VLC')
  const quick = () =>
    screen.getByRole<HTMLInputElement>('switch', { name: new RegExp(t('SettingsDialog.ShowQuickVLCButton')) })
  expect(quick().disabled).toBe(true)
  await toggle(t('SettingsDialog.UseVLC'))
  await userEvent.click(quick())
  expect(['playAction', 'isVlcUsed', 'showQuickVlcButton'].map(name => localStorage.getItem(name))).toEqual([
    '"VLC"',
    'true',
    'true',
  ])
  expect(screen.getByText(/xdg-mime/)).toBeTruthy()
  expect(saved(requests)).toEqual([])
})

test('look and language change at once', async () => {
  open('look')
  await userEvent.selectOptions(await screen.findByLabelText(t('Theme')), 'dark')
  expect(localStorage.getItem('themeMode')).toContain('dark')
  const language = screen.getByLabelText(t('Language'))
  expect(within(language).getAllByRole('option')).toHaveLength(7)
  await userEvent.selectOptions(language, 'fr')
  await waitFor(() => expect(i18n.language).toBe('fr'))
  await act(async () => void (await i18n.changeLanguage('en')))
})

describe('who may use the server', () => {
  const LISTS = {
    whitelist: '10.0.0.0/8',
    blacklist: '',
    default_referers: ['lampa.mx'],
    default_referers_enabled: true,
  }

  test('the lists are saved with a button of their own', async () => {
    const { requests } = open('access', false, {
      '/waf': (body: object) => ('blacklist' in body ? { ...LISTS, ...body } : LISTS),
    })
    const field = await screen.findByLabelText(new RegExp(t('WAF.Blacklist')))
    const button = () => screen.getByRole<HTMLButtonElement>('button', { name: t('WAF.SaveLists') })
    expect(button().disabled).toBe(true)
    fireEvent.change(field, { target: { value: '1.2.3.4' } })
    await userEvent.click(button())
    expect(await screen.findByText(t('WAF.Saved'))).toBeTruthy()
    expect(requests.filter(({ path }) => path === '/waf').pop()?.body).toEqual({
      whitelist: '10.0.0.0/8',
      blacklist: '1.2.3.4',
      referers: '',
      default_referers_enabled: true,
    })
    expect(button().disabled).toBe(true)
  })

  test('what is typed in while they are being saved stays', async () => {
    let finish = () => {}
    open('access', false, {
      '/waf': (body: object) =>
        'blacklist' in body ? new Promise(resolve => (finish = () => resolve({ ...LISTS, ...body }))) : LISTS,
    })
    const field = await screen.findByLabelText<HTMLTextAreaElement>(new RegExp(t('WAF.Blacklist')))
    fireEvent.change(field, { target: { value: '1.2.3.4' } })
    await userEvent.click(screen.getByRole('button', { name: t('WAF.SaveLists') }))
    fireEvent.change(field, { target: { value: '1.2.3.4\n5.6.7.8' } })
    await act(async () => finish())
    expect(await screen.findByText(t('WAF.Saved'))).toBeTruthy()
    expect(field.value).toBe('1.2.3.4\n5.6.7.8')
    expect(changedLists.get()).toEqual({ blacklist: '1.2.3.4\n5.6.7.8' })
  })

  test('says which lines are wrong, and does not let anybody write what is read-only', async () => {
    open('access', false, {
      '/waf': { ...LISTS, read_only: true, warnings: [{ list: 'blacklist', line: 3, code: 'invalid_ip' }] },
    })
    expect((await screen.findByRole('alert')).textContent).toContain('3')
    expect(screen.getByText(t('WAF.ReadOnlyHint'))).toBeTruthy()
    expect(screen.getByLabelText<HTMLTextAreaElement>(new RegExp(t('WAF.Blacklist'))).disabled).toBe(true)
  })
})

describe('HTTPS', () => {
  const STATUS = {
    enabled: true,
    port: 8091,
    http_enabled: true,
    cert: { source: 'self-signed', not_after: '2030-01-01T00:00:00Z', dns_names: ['home.lan'] },
  }

  test('the certificate is made anew, uploaded, or taken from paths', async () => {
    const { requests } = open('https', true, {
      '/ssl/status': STATUS,
      '/ssl/regenerate': STATUS,
      '/ssl/paths': { ...STATUS, cert: { source: 'user', cert_file: '/a.pem', key_file: '/a.key' } },
    })
    expect(await screen.findByText('home.lan')).toBeTruthy()
    expect(screen.getByRole('link', { name: t('HTTPSSettings.Download') }).getAttribute('href')).toMatch(/\/ssl\/cert$/)
    await userEvent.click(screen.getByRole('button', { name: t('HTTPSSettings.Regenerate') }))
    expect(await screen.findByText(t('HTTPSSettings.Regenerated'))).toBeTruthy()
    expect(screen.getByRole<HTMLButtonElement>('button', { name: t('HTTPSSettings.Upload') }).disabled).toBe(true)
    fireEvent.change(screen.getByLabelText(t('HTTPSSettings.CertPath')), { target: { value: '/a.pem' } })
    fireEvent.change(screen.getByLabelText(t('HTTPSSettings.KeyPath')), { target: { value: '/a.key' } })
    await userEvent.click(screen.getByRole('button', { name: t('HTTPSSettings.UsePaths') }))
    expect(await screen.findByText(t('HTTPSSettings.PathsApplied'))).toBeTruthy()
    expect(requests.find(({ path }) => path === '/ssl/paths')?.body).toEqual({ cert: '/a.pem', key: '/a.key' })
    expect(screen.getByRole('button', { name: t('HTTPSSettings.UseSelfSigned') })).toBeTruthy()
  })

  test('nothing can be changed if the certificate comes from the command line', async () => {
    open('https', true, { '/ssl/status': { ...STATUS, cert_from_flags: true } })
    expect(await screen.findByText(t('HTTPSSettings.FromFlagsHint'))).toBeTruthy()
    expect(screen.getByRole<HTMLButtonElement>('button', { name: t('HTTPSSettings.Regenerate') }).disabled).toBe(true)
    expect(screen.getByLabelText<HTMLInputElement>(t('HTTPSSettings.CertPath')).disabled).toBe(true)
  })
})

test('the settings of GStreamer are saved with a button of their own', async () => {
  const { requests } = open('gstreamer', true, {
    '/gst/settings': { built_in: true, config: { GSTVersion: 1.24, MaxTasks: 2, Kept: 'yes' } },
    '/gst/echo': { gstreamer: { found: true, works: true }, gst_discoverer: { found: false } },
  })
  expect(await screen.findByText(t('GStreamer.StatusWorks'))).toBeTruthy()
  expect(screen.getByText(t('GStreamer.StatusMissing'))).toBeTruthy()
  fireEvent.change(screen.getByLabelText(new RegExp(t('GStreamer.MaxTasks'))), { target: { value: '5' } })
  await toggle(t('GStreamer.TranscodeAV1'))
  await userEvent.click(screen.getByRole('button', { name: t('GStreamer.SaveSettings') }))
  expect(await screen.findByText(t('GStreamer.SettingsSaved'))).toBeTruthy()
  const sent = () =>
    requests.filter(({ path, body }) => path === '/gst/settings' && body.action).map(({ body }) => body)
  expect(sent()).toEqual([
    { action: 'set', config: { GSTVersion: 1.24, MaxTasks: 5, Kept: 'yes', TranscodeAV1: true } },
  ])
  const box = within(await region(t('GStreamer.Settings')))
  await userEvent.click(box.getByRole('button', { name: t('SettingsDialog.ResetToDefault') }))
  await waitFor(() => expect(sent()[1]).toEqual({ action: 'def' }))
})

test('what is changed in GStreamer while it is being saved stays', async () => {
  let finish = () => {}
  let config: object = { GSTVersion: 1.24, MaxTasks: 2 }
  open('gstreamer', true, {
    '/gst/settings': async (body: { action?: string; config: object }) => {
      if (body.action) {
        await new Promise<void>(resolve => (finish = resolve))
        config = body.config
      }
      return { built_in: true, config }
    },
  })
  const field = await screen.findByLabelText<HTMLInputElement>(new RegExp(t('GStreamer.MaxTasks')))
  fireEvent.change(field, { target: { value: '5' } })
  await userEvent.click(screen.getByRole('button', { name: t('GStreamer.SaveSettings') }))
  fireEvent.change(field, { target: { value: '7' } })
  await act(async () => finish())
  expect(await screen.findByText(t('GStreamer.SettingsSaved'))).toBeTruthy()
  expect(config).toMatchObject({ MaxTasks: 5 })
  fireEvent.blur(field)
  expect(field.value).toBe('7')
})

test('where the settings are kept has a button of its own', async () => {
  const { requests } = open('system', true, { '/storage/settings': { status: 'ok' } })
  await userEvent.selectOptions(await screen.findByLabelText(new RegExp(t('SettingsDialog.SettingsStorage'))), 'bbolt')
  await userEvent.click(screen.getByRole('button', { name: t('SettingsDialog.SaveStorageSettings') }))
  expect(await screen.findByText(t('SettingsDialog.StorageSettingsSaved'))).toBeTruthy()
  expect(requests.find(({ path }) => path === '/storage/settings')?.body).toMatchObject({ settings: 'bbolt' })
  expect(saved(requests)).toEqual([])
})

import { act, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { vi } from 'vitest'

import { brand } from '~/brand'
import { saveText } from '~/lib/library'
import { measureDownload, measurePing } from '~/lib/speedTest'
import { actions, FILM, SERIES, show, t, usualServer } from '~/test/tools'
import { Server } from './Server'
import { shareOf } from './SpeedTest'

vi.mock('~/lib/speedTest', async original => ({
  ...(await original<typeof import('~/lib/speedTest')>()),
  measurePing: vi.fn(),
  measureDownload: vi.fn(),
}))
vi.mock('~/lib/library', async original => ({
  ...(await original<typeof import('~/lib/library')>()),
  saveText: vi.fn(),
}))

const RUNTIME = {
  friendly_name: 'Home',
  dlna_enabled: true,
  shutdown_enabled: true,
  bt: {
    active_streams: 2,
    torrent_count: 7,
    download_speed: 1_000_000,
    raw_stat: 'raw numbers',
    torrents: [{ ...SERIES, stat_string: 'Torrent working', loaded_size: 1024 }],
  },
}

afterEach(() => vi.useRealTimers())

test('the marks of the dial are equally far from each other', () => {
  expect([0, 5, 7.5, 10, 2500, 9999].map(shareOf)).toEqual([0, 1 / 8, 1.5 / 8, 2 / 8, 1, 1])
})

test('the speed test shows how it goes and what came out', async () => {
  usualServer()
  let finish = () => {}
  vi.mocked(measurePing).mockResolvedValue({ ping: 3.21, jitter: 0.5 })
  vi.mocked(measureDownload).mockImplementation(async (_, onProgress) => {
    onProgress({ time: 1000, speed: 120, received: 1024 ** 2 })
    await new Promise<void>(resolve => (finish = resolve))
    return { time: 10_000, speed: 456.78, received: 5 * 1024 ** 2 }
  })
  show(<Server />)
  const box = within(screen.getByRole('region', { name: t('SpeedTest') }))
  await userEvent.click(box.getByRole('button', { name: t('SpeedTestRun') }))
  expect(await box.findByText('120.0')).toBeTruthy()
  expect(box.getByText(`3.2 ${t('SpeedTester.Ms')}`)).toBeTruthy()
  await act(async () => finish())
  expect(box.getByRole('status').textContent).toContain('456.8')
  expect(box.getByRole('button', { name: t('SpeedTester.Again') })).toBeTruthy()
})

test('the speed test can be stopped, and says if it fails', async () => {
  usualServer()
  let signal: AbortSignal | undefined
  vi.mocked(measurePing).mockImplementation(given => {
    signal = given
    return new Promise(() => {})
  })
  show(<Server />)
  await userEvent.click(screen.getByRole('button', { name: t('SpeedTestRun') }))
  await userEvent.click(screen.getByRole('button', { name: t('Cancel') }))
  expect(signal?.aborted).toBe(true)
  vi.mocked(measurePing).mockRejectedValue(new Error('gone'))
  await userEvent.click(screen.getByRole('button', { name: t('SpeedTestRun') }))
  expect(await screen.findByRole('alert')).toBeTruthy()
})

test('the server is turned off after a question and some seconds', async () => {
  const requests = usualServer({ '/runtime/status': RUNTIME, '/shutdown': '' })
  vi.useFakeTimers({ shouldAdvanceTime: true })
  show(<Server />)
  expect(await screen.findByText('2')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: t('CloseServer') }))
  const dialog = within(screen.getByRole('dialog'))
  const yes = () => dialog.getByRole<HTMLButtonElement>('button', { name: new RegExp(`^${t('TurnOff')}`) })
  expect(yes().disabled).toBe(true)
  for (let seconds = 0; seconds < 5; seconds += 1) await act(async () => void vi.advanceTimersByTime(1000))
  fireEvent.click(yes())
  expect(requests.some(({ path }) => path === '/shutdown')).toBe(true)
})

test('the server says what it is and where it can be reached', async () => {
  const network = {
    http_port: 8090,
    https_port: 8091,
    peers_port: 43727,
    local_ips: ['2001:db8::5', '192.168.1.5', '10.0.0.1', '10.0.0.2', '10.0.0.3', '10.0.0.4'],
    public_ips: [],
  }
  usualServer({ '/runtime/status': { ...RUNTIME, network } })
  show(<Server />)
  const box = within(screen.getByRole('region', { name: brand.name }))
  expect(await box.findByText('8090 (HTTP), 8091 (HTTPS)')).toBeTruthy()
  expect(await box.findByText('MatriX.1')).toBeTruthy()
  expect(box.getByText('43727')).toBeTruthy()
  expect(box.getByText(t('NotKnown'))).toBeTruthy()
  // those that are easy to type come first
  expect(box.queryByText('2001:db8::5')).toBeNull()
  await userEvent.click(box.getByRole('button', { name: t('MoreCount', { number: 2 }) }))
  expect(box.getByText('2001:db8::5')).toBeTruthy()
})

test('there is no button to turn it off where the server does not allow that', async () => {
  usualServer({ '/runtime/status': { ...RUNTIME, shutdown_enabled: false } })
  show(<Server />)
  await screen.findByText('2')
  expect(screen.queryByRole('button', { name: t('CloseServer') })).toBeNull()
})

test('the state of the server, with what it says itself', async () => {
  usualServer({ '/runtime/status': RUNTIME })
  show(<Server part='status' />)
  expect(await screen.findByText('Home')).toBeTruthy()
  expect(screen.getByText('DLNA').className).toContain('service-on')
  expect(screen.getByText('FUSE').className).not.toContain('service-on')
  const row = within(screen.getByRole('table')).getByRole('link', { name: 'Pioneer One' })
  expect(row.getAttribute('href')).toBe(`#/torrent/${SERIES.hash}`)
  await userEvent.click(screen.getByRole('button', { name: t('ShowRawStat') }))
  expect(screen.getByText('raw numbers')).toBeTruthy()
  expect(screen.getByRole('link', { name: t('ApiDocs') }).getAttribute('href')).toMatch(/swagger\/$/)
})

test('the log is filtered, and what is written can be changed', async () => {
  const answer = { level: 'info', subsystems: ['dht', 'web'], entries: [{ time: '1', level: 'warn', line: 'careful' }] }
  const requests = usualServer({ '/logs': answer, '/logs/level': {} })
  show(<Server part='log' />)
  expect((await screen.findByText('careful')).className).toBe('log-warn')
  const asked = () => requests.filter(({ path }) => path === '/logs').pop()?.query
  await userEvent.selectOptions(screen.getByLabelText(t('Logs.Show')), 'error')
  await userEvent.selectOptions(screen.getByLabelText(t('Logs.Part')), 'dht')
  await userEvent.type(screen.getByLabelText(t('Logs.Search')), 'x')
  await waitFor(() => expect(asked()).toMatchObject({ level: 'error', sub: 'dht', q: 'x' }))
  await userEvent.selectOptions(screen.getByLabelText(t('Logs.Write')), 'debug')
  await waitFor(() => expect(actions(requests, '/logs/level')).toEqual([{ level: 'debug' }]))
  expect(screen.getByRole('link', { name: t('Download') }).getAttribute('href')).toMatch(/\/logs\/download$/)
})

test('the library is saved in three formats', async () => {
  usualServer({ '/torrents': [FILM, { ...SERIES, torrs_hash: 'token' }] })
  show(<Server part='library' />)
  await waitFor(() =>
    expect(screen.getByRole<HTMLButtonElement>('button', { name: t('ExportJson') }).disabled).toBe(false),
  )
  for (const name of ['ExportJson', 'ExportMagnets', 'ExportTorrs']) {
    await userEvent.click(screen.getByRole('button', { name: t(name) }))
  }
  const [json, magnets, torrs] = vi.mocked(saveText).mock.calls.map(([, text]) => text)
  expect(json).toContain(FILM.hash)
  expect(magnets).toMatch(/^magnet:/)
  expect(torrs).toContain(`xt=urn:btih:${FILM.hash}`)
  expect(torrs).toContain('torrs://token')
})

test('a library is read from a text or a file, one after another, and the result is counted', async () => {
  const requests = usualServer({
    '/torrents': ({ action, link }: Record<string, string>) =>
      action === 'list' ? [] : link.startsWith('e') ? new Error('no') : {},
  })
  show(<Server part='library' />)
  const file = new File([`magnet:?xt=urn:btih:${'d'.repeat(40)}\n${'e'.repeat(40)}`], 'library.txt')
  await userEvent.upload(document.querySelector<HTMLInputElement>('input[type=file]')!, file)
  await waitFor(() => expect(screen.getByLabelText<HTMLTextAreaElement>(t('Links')).value).toContain('magnet:'))
  await userEvent.click(screen.getByRole('button', { name: t('Import') }))
  await screen.findByText(t('ImportLibraryResult', { ok: 1, fail: 1, total: 2 }))
  expect(actions(requests, '/torrents')).toHaveLength(2)
})

test('everything is removed after a question only', async () => {
  const requests = usualServer()
  vi.useFakeTimers({ shouldAdvanceTime: true })
  show(<Server part='library' />)
  fireEvent.click(await screen.findByRole('button', { name: t('RemoveAll') }))
  const dialog = within(screen.getByRole('dialog', { name: t('DeleteTorrents?') }))
  expect(actions(requests, '/torrents')).toEqual([])
  for (let seconds = 0; seconds < 5; seconds += 1) await act(async () => void vi.advanceTimersByTime(1000))
  fireEvent.click(dialog.getByRole('button', { name: t('RemoveAll') }))
  expect(actions(requests, '/torrents')).toEqual([{ action: 'wipe' }])
})

test('about the program: version, links and thanks', async () => {
  usualServer()
  show(<Server part='about' />)
  expect(await screen.findByText('MatriX.1')).toBeTruthy()
  expect(screen.getByRole('link', { name: t('ProjectSource') }).getAttribute('href')).toBe(brand.source)
  expect(screen.getByRole('link', { name: '@Kigba' })).toBeTruthy()
  expect(screen.getByRole('link', { name: '@wpresident' })).toBeTruthy()
})

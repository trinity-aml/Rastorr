import { vi } from 'vitest'

import { castMedia, loadCastSdk, type Sdk } from './cast'

const page = window as unknown as Sdk

const SDK_CALLBACK = '__onGCastApiAvailable'

beforeEach(() => {
  Object.defineProperty(window, 'isSecureContext', { configurable: true, value: true })
  vi.resetModules()
  document.body.innerHTML = ''
  delete page.cast
  delete page.chrome
  delete page[SDK_CALLBACK]
})

test('HTTP never requests the SDK', async () => {
  Object.defineProperty(window, 'isSecureContext', { configurable: true, value: false })
  await expect(loadCastSdk()).rejects.toThrow('HTTPS')
  expect(document.querySelector('script')).toBeNull()
})

test('concurrent consumers share initialization and preserve the previous callback', async () => {
  const { loadCastSdk: load } = await import('./cast')
  const previous = vi.fn()
  page[SDK_CALLBACK] = previous
  const first = load()
  const second = load()
  expect(document.querySelectorAll('script')).toHaveLength(1)
  const context = { setOptions: vi.fn() }
  page.cast = { framework: { CastContext: { getInstance: () => context } } }
  page.chrome = {
    cast: { media: { DEFAULT_MEDIA_RECEIVER_APP_ID: 'default' }, AutoJoinPolicy: { PAGE_SCOPED: 'page' } },
  }
  page[SDK_CALLBACK](true)
  await expect(first).resolves.toBe(context)
  await expect(second).resolves.toBe(context)
  expect(context.setOptions).toHaveBeenCalledTimes(1)
  expect(context.setOptions).toHaveBeenCalledWith({ receiverApplicationId: 'default', autoJoinPolicy: 'page' })
  expect(previous).toHaveBeenCalledWith(true)
})

test.each(['unavailable', 'error', 'timeout'])('SDK %s settles and allows a later retry', async reason => {
  vi.useFakeTimers()
  const { loadCastSdk: load } = await import('./cast')
  const pending = load().catch(error => error)
  if (reason === 'unavailable') page[SDK_CALLBACK](false)
  if (reason === 'error') document.querySelector('script')!.dispatchEvent(new Event('error'))
  if (reason === 'timeout') vi.runOnlyPendingTimers()
  await expect(pending).resolves.toMatchObject({ message: 'Unavailable' })
  const retry = load().catch(error => error)
  page[SDK_CALLBACK](false)
  await expect(retry).resolves.toMatchObject({ message: 'Unavailable' })
  vi.useRealTimers()
})

test('media URL rewriting preserves proxy path and query with direct and HLS MIME', () => {
  expect(castMedia('https://ui.example/proxy/sample.mp4?play=1', 'https://media.example', false)).toEqual({
    url: 'https://media.example/proxy/sample.mp4?play=1',
    mime: 'video/mp4',
  })
  expect(castMedia('/proxy/master.m3u8?play=1', 'https://media.example', true)).toEqual({
    url: 'https://media.example/proxy/master.m3u8?play=1',
    mime: 'application/x-mpegURL',
  })
})

test.each([
  'ftp://media.example/sample.mp4',
  'https://user:secret@media.example/sample.mp4',
  'http://localhost/sample.mp4',
  'http://127.0.0.2/sample.mp4',
  'http://[::1]/sample.mp4',
  'http://0.0.0.0/sample.mp4',
  'http://localhost./sample.mp4',
  'http://[::]/sample.mp4',
  'http://[::ffff:127.0.0.2]/sample.mp4',
])('rejects receiver-unreachable or unsafe URL %s', source => {
  expect(() => castMedia(source)).toThrow('Url')
})

test('rejects credentials in the external media base and unsupported containers', () => {
  expect(() => castMedia('/sample.mp4', 'https://user:secret@media.example')).toThrow('Url')
  expect(() => castMedia('https://media.example/sample.mkv')).toThrow('Media')
  expect(() => castMedia('ftp://media.example/sample.mp4', 'https://media.example')).toThrow('Url')
})

import { externalLink } from '~/lib/mediaBase'
import { getMimeType } from '~/lib/mime'

const SDK_URL = 'https://www.gstatic.com/cv/js/sender/v1/cast_sender.js?loadCastFramework=1'
const SDK_CALLBACK = '__onGCastApiAvailable'

// Google has no types for what its script puts into the window.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type Sdk = any
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export const sdkWindow = () => window as unknown as { cast?: Sdk; chrome?: Sdk; [name: string]: any }

export type CastError = 'HTTPS' | 'Unavailable' | 'Url' | 'Media' | 'Session' | 'Load'

let pending: Promise<Sdk> | undefined
let context: Sdk

// There is one SDK and one context in a page
export const loadCastSdk = (): Promise<Sdk> => {
  if (!window.isSecureContext) return Promise.reject(new Error('HTTPS'))
  if (context) return Promise.resolve(context)
  if (pending) return pending

  const page = sdkWindow()
  pending = new Promise((resolve, reject) => {
    const previous = page[SDK_CALLBACK]
    let script: HTMLScriptElement | undefined
    let timer = 0
    let isSettled = false
    const finish = (isAvailable: boolean) => {
      if (isSettled) return
      isSettled = true
      window.clearTimeout(timer)
      if (page[SDK_CALLBACK] === callback) page[SDK_CALLBACK] = previous
      try {
        if (!isAvailable || !page.cast?.framework || !page.chrome?.cast) throw new Error('Unavailable')
        const api = page.chrome.cast
        context = page.cast.framework.CastContext.getInstance()
        context.setOptions({
          receiverApplicationId: api.media.DEFAULT_MEDIA_RECEIVER_APP_ID,
          autoJoinPolicy: api.AutoJoinPolicy.PAGE_SCOPED,
        })
        resolve(context)
      } catch {
        context = undefined
        script?.remove()
        reject(new Error('Unavailable'))
      }
    }
    const callback = (isAvailable: boolean) => {
      try {
        previous?.(isAvailable)
      } finally {
        finish(isAvailable)
      }
    }
    page[SDK_CALLBACK] = callback
    if (page.cast?.framework && page.chrome?.cast) {
      finish(true)
    } else {
      script = document.createElement('script')
      script.src = SDK_URL
      script.async = true
      script.onerror = () => finish(false)
      timer = window.setTimeout(() => finish(false), 15000)
      document.body.appendChild(script)
    }
  }).catch(error => {
    pending = undefined
    throw error
  })
  return pending
}

const isWeb = ({ protocol }: URL) => ['http:', 'https:'].includes(protocol)

// The address and the type of a film for the TV. Throws 'Url' if a TV cannot reach it.
export const castMedia = (source: string, base?: string | null, hls = false) => {
  let url: URL
  try {
    const original = new URL(source, window.location.href)
    const target = base ? new URL(base) : original
    if (![original, target].every(address => isWeb(address) && !address.username && !address.password)) {
      throw new Error()
    }
    url = externalLink(source, base)
    const host = url.hostname.toLowerCase().replace(/\.$/, '')
    const isHere =
      /^(?:.+\.)?localhost$/.test(host) ||
      /^\[::(?:1|ffff:7f[0-9a-f]{2}:.*)?\]$/.test(host) ||
      host === '0.0.0.0' ||
      host.startsWith('127.')
    if (!isWeb(url) || isHere) throw new Error()
  } catch {
    throw new Error('Url')
  }
  const mime = hls ? 'application/x-mpegURL' : getMimeType(url.pathname)
  if (!mime) throw new Error('Media')
  return { url: url.href, mime }
}

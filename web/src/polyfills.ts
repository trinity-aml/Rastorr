// What browsers of older TVs do not know and the libraries use
const define = (target: object, name: string, value: unknown) => {
  if (!(name in target)) Object.defineProperty(target, name, { value, configurable: true, writable: true })
}

define(Object, 'fromEntries', (entries: Iterable<[string, unknown]>) => {
  const result: Record<string, unknown> = {}
  for (const [key, value] of entries) result[key] = value
  return result
})

define(Promise, 'allSettled', (promises: Iterable<unknown>) =>
  Promise.all(
    [...promises].map(promise =>
      Promise.resolve(promise).then(
        value => ({ status: 'fulfilled', value }),
        reason => ({ status: 'rejected', reason }),
      ),
    ),
  ),
)

function at(this: ArrayLike<unknown>, index: number) {
  const place = Math.trunc(index) || 0
  return this[place < 0 ? place + this.length : place]
}
define(Array.prototype, 'at', at)
define(String.prototype, 'at', at)

define(Object, 'hasOwn', (target: object, name: PropertyKey) => Object.prototype.hasOwnProperty.call(target, name))

define(window, 'globalThis', window)
define(window, 'queueMicrotask', (callback: () => void) => void Promise.resolve().then(callback))

export {}

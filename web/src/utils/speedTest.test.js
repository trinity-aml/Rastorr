import { measureDownload, measurePing } from './speedTest'

let now
const { signal } = new AbortController()
const MB = 1e6
// Every read takes so many milliseconds and brings so many bytes
const download = parts => {
  const cancel = jest.fn(() => Promise.resolve())
  const read = jest.fn(async () => {
    const [time, length] = parts.length > 1 ? parts.shift() : parts[0]
    now += time
    return length === null ? { done: true } : { done: false, value: { length } }
  })
  global.fetch = jest.fn(async () => ({ ok: true, body: { getReader: () => ({ read, cancel }) } }))
  return { cancel, read }
}

beforeEach(() => {
  now = 0
  jest.spyOn(performance, 'now').mockImplementation(() => now)
  window.Response = class {
    get body() {
      return this.stream
    }
  }
})
afterEach(() => {
  jest.restoreAllMocks()
  delete global.fetch
  delete window.Response
})

test('the ping is that of an open connection', async () => {
  const times = [500, 10, 12, 10, 12, 10, 12, 10, 12, 10, 12]
  global.fetch = jest.fn(async () => {
    now += times.shift()
    return { ok: true, text: async () => '' }
  })
  const { ping, jitter } = await measurePing(signal)
  expect([ping, jitter]).toEqual([12, 2])

  global.fetch = jest.fn(async () => ({ ok: false, status: 401 }))
  await expect(measurePing(signal)).rejects.toThrow('401')
})

test('it takes ten seconds, and the slow start does not count', async () => {
  const { cancel } = download([...Array(4).fill([500, 0]), [500, 5 * MB]])
  const progress = []
  const result = await measureDownload(signal, step => progress.push(step))
  expect(result.time).toBe(10000)
  expect(cancel).toHaveBeenCalled()
  // 80 Mbit/s from the second second on; 1.5 to 2 s without anything are part of the average
  expect(result.received).toBe(80 * MB)
  expect(result.speed).toBeCloseTo((80 * 8) / 8.5, 5)
  expect(progress).toHaveLength(20)
  expect(progress[3].speed).toBe(0)
  expect(progress[19].speed).toBe(80)
})

test('a file that ends earlier is enough', async () => {
  download([
    [1000, 100 * MB],
    [0, null],
  ])
  const result = await measureDownload(signal, () => {})
  expect(result).toEqual({ time: 1000, received: 100 * MB, speed: 800 })
})

test('a browser without streams loads a small file', async () => {
  delete window.Response
  global.fetch = jest.fn(async () => ({
    ok: true,
    arrayBuffer: async () => {
      now += 2000
      return { byteLength: 100 * MB }
    },
  }))
  const result = await measureDownload(signal, () => {})
  expect(result.speed).toBe(400)
  expect(global.fetch.mock.calls[0][0]).toMatch(/\/download\/100$/)
})

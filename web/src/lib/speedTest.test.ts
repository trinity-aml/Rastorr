import { measureDownload, measurePing, type Progress } from './speedTest'

let now = 0
const { signal } = new AbortController()
const MB = 1e6
const answerWith = (answer: () => unknown) =>
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => answer()),
  )
// Every read takes so many milliseconds and brings so many bytes
const download = (parts: [number, number | null][]) => {
  const cancel = vi.fn(() => Promise.resolve())
  const read = vi.fn(async () => {
    const [time, length] = parts.length > 1 ? parts.shift()! : parts[0]
    now += time
    return length === null ? { done: true } : { done: false, value: { length } }
  })
  answerWith(() => ({ ok: true, body: { getReader: () => ({ read, cancel }) } }))
  return cancel
}

beforeEach(() => {
  now = 0
  vi.spyOn(performance, 'now').mockImplementation(() => now)
})

test('the ping is that of an open connection', async () => {
  const times = [500, 10, 12, 10, 12, 10, 12, 10, 12, 10, 12]
  answerWith(() => {
    now += times.shift()!
    return { ok: true, text: async () => '' }
  })
  expect(await measurePing(signal)).toEqual({ ping: 12, jitter: 2 })

  answerWith(() => ({ ok: false, status: 401 }))
  await expect(measurePing(signal)).rejects.toThrow('401')
})

test('it takes ten seconds, and the slow start does not count', async () => {
  const cancel = download([
    [500, 0],
    [500, 0],
    [500, 0],
    [500, 0],
    [500, 5 * MB],
  ])
  const progress: Progress[] = []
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
  expect(await measureDownload(signal, () => {})).toEqual({ time: 1000, received: 100 * MB, speed: 800 })
})

test('a browser without streams loads a small file', async () => {
  vi.stubGlobal('Response', class {})
  answerWith(() => ({
    ok: true,
    arrayBuffer: async () => {
      now += 2000
      return { byteLength: 100 * MB }
    },
  }))
  expect((await measureDownload(signal, () => {})).speed).toBe(400)
  expect(vi.mocked(fetch).mock.calls[0][0]).toMatch(/\/download\/100$/)
})

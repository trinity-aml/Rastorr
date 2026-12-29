import { downloadHost, echoHost } from './Hosts'

export const DURATION = 10 * 1000
// At first a connection only gets going, that says nothing about its speed
const WARM_UP = 1500
// The speed shown meanwhile is that of the last second
const RECENT = 1000
const EVERY = 100
const PINGS = 10

const clock = () => performance.now()

// Megabits per second from one of the `{ time, received }` to the last one
const speedBetween = (from, to) =>
  to.time > from.time ? ((to.received - from.received) * 8) / 1000 / (to.time - from.time) : 0

const speedSince = (samples, time) => {
  const last = samples[samples.length - 1]
  return speedBetween(samples.find(sample => sample.time >= time) || samples[0], last)
}

export const measurePing = async signal => {
  const times = []
  for (let i = 0; i <= PINGS; i += 1) {
    const started = clock()
    // one after another, or they would hold up each other
    // eslint-disable-next-line no-await-in-loop
    const answer = await fetch(echoHost(), { signal, cache: 'no-store' })
    if (!answer.ok) throw new Error(`status ${answer.status}`)
    // eslint-disable-next-line no-await-in-loop
    await answer.text()
    times.push(clock() - started)
  }
  // the first one may have to connect
  times.shift()
  const jitter = times.slice(1).reduce((sum, time, index) => sum + Math.abs(time - times[index]), 0) / (PINGS - 1)
  return { ping: [...times].sort((a, b) => a - b)[PINGS / 2], jitter }
}

// Loads zeros from the server for ten seconds, over one connection like a player. `onProgress` and the
// result get `{ speed, received, time }`, in megabits per second, bytes and milliseconds.
export const measureDownload = async (signal, onProgress) => {
  // Without streams the whole file would be kept in memory
  const canStop = 'body' in (window.Response?.prototype || {})
  const asked = clock()
  const answer = await fetch(downloadHost(canStop ? 100 * 1024 : 100), { signal, cache: 'no-store' })
  if (!answer.ok) throw new Error(`status ${answer.status}`)
  if (!canStop) {
    const received = (await answer.arrayBuffer()).byteLength
    const end = { time: clock() - asked, received }
    return { ...end, speed: speedBetween({ time: 0, received: 0 }, end) }
  }

  const reader = answer.body.getReader()
  const started = clock()
  const samples = [{ time: 0, received: 0 }]
  let received = 0
  const stop = () => reader.cancel().catch(() => {})
  // also when nothing comes any more
  const timer = window.setTimeout(stop, DURATION)
  try {
    for (;;) {
      // eslint-disable-next-line no-await-in-loop
      const { done, value } = await reader.read()
      const time = clock() - started
      received += value?.length || 0
      const isOver = done || time >= DURATION
      if (isOver || time - samples[samples.length - 1].time >= EVERY) {
        samples.push({ time, received })
        onProgress({ time, received, speed: speedSince(samples, time - RECENT) })
      }
      if (isOver) break
    }
  } finally {
    window.clearTimeout(timer)
    stop()
  }
  const { time } = samples[samples.length - 1]
  return { time, received, speed: speedSince(samples, time > 2 * WARM_UP ? WARM_UP : 0) }
}

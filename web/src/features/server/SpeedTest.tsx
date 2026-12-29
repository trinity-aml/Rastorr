import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { formatSize } from '~/lib/format'
import { DURATION, measureDownload, measurePing } from '~/lib/speedTest'

// The speeds on the dial. They are equally far from each other, so that slow connections have room too.
const MARKS = [0, 5, 10, 50, 100, 250, 500, 1000, 2500]
// Degrees from the top to either end
const HALF = 120
const CENTER = 160
const RADIUS = 136
const LABELS = 106

// Where a speed in megabits per second is on the dial, from 0 to 1
export const shareOf = (speed: number) => {
  const next = MARKS.findIndex(mark => mark > speed)
  if (next < 0) return 1
  if (!next) return 0
  const [from, to] = [MARKS[next - 1], MARKS[next]]
  return (next - 1 + (speed - from) / (to - from)) / (MARKS.length - 1)
}

const pointAt = (share: number, radius: number) => {
  const angle = ((share * 2 - 1) * HALF * Math.PI) / 180
  return [CENTER + radius * Math.sin(angle), CENTER - radius * Math.cos(angle)]
}

const ARC = `M${pointAt(0, RADIUS).join(' ')}A${RADIUS} ${RADIUS} 0 1 1 ${pointAt(1, RADIUS).join(' ')}`

const Dial = ({ speed }: { speed: number }) => (
  <svg className='dial' viewBox='0 0 320 246' aria-hidden='true'>
    <path className='dial-track' d={ARC} />
    <path className='dial-arc' d={ARC} pathLength={100} style={{ strokeDashoffset: 100 - shareOf(speed) * 100 }} />
    {MARKS.map((mark, index) => {
      const [x, y] = pointAt(index / (MARKS.length - 1), LABELS)
      return (
        <text key={mark} x={x} y={y + 5} className={speed >= mark && speed > 0 ? 'dial-reached' : ''}>
          {mark}
        </text>
      )
    })}
  </svg>
)

const NOTHING = {
  ping: undefined as number | undefined,
  jitter: undefined as number | undefined,
  speed: 0,
  received: 0,
  curve: [] as { time: number; speed: number }[],
}

// The speed over the ten seconds, which also shows how much of them is over
const Curve = ({ curve }: { curve: typeof NOTHING.curve }) => {
  const highest = Math.max(...curve.map(({ speed }) => speed), 1)
  const place = (time: number) => Math.min(time / DURATION, 1) * 100
  const line = curve.map(({ time, speed }) => `${place(time)} ${40 - (speed / highest) * 36}`).join('L')
  return (
    <svg className='dial-curve' viewBox='0 0 100 40' preserveAspectRatio='none' aria-hidden='true'>
      {line && <path className='chart-wash' d={`M0 40L${line}L${place(curve[curve.length - 1].time)} 40Z`} />}
      {line && <path className='chart-line' d={`M0 40L${line}`} />}
    </svg>
  )
}

const speedText = (speed: number) => speed.toFixed(speed >= 1000 ? 0 : speed >= 100 ? 1 : 2)

// How fast this device can load from the server, which is what a film needs. The speed of the internet is another
// thing.
export const SpeedTest = () => {
  const { t } = useTranslation()
  const [phase, setPhase] = useState<'ready' | 'ping' | 'download' | 'done' | 'failed'>('ready')
  const [found, setFound] = useState(NOTHING)
  const request = useRef<AbortController | null>(null)
  useEffect(() => () => request.current?.abort(), [])
  const isRunning = phase === 'ping' || phase === 'download'

  const run = async () => {
    const current = new AbortController()
    const { signal } = current
    request.current = current
    const update = (changes: (known: typeof NOTHING) => Partial<typeof NOTHING>) =>
      !signal.aborted && setFound(known => ({ ...known, ...changes(known) }))
    setFound(NOTHING)
    setPhase('ping')
    try {
      const answer = await measurePing(signal)
      update(() => answer)
      if (signal.aborted) return
      setPhase('download')
      const { speed, received } = await measureDownload(signal, progress =>
        update(({ curve }) => ({
          speed: progress.speed,
          received: progress.received,
          curve: [...curve, { time: progress.time, speed: progress.speed }],
        })),
      )
      update(() => ({ speed, received }))
      if (!signal.aborted) setPhase('done')
    } catch {
      if (!signal.aborted) setPhase('failed')
    }
  }
  const stop = () => {
    request.current?.abort()
    setFound(NOTHING)
    setPhase('ready')
  }

  const milliseconds = (time?: number) =>
    time === undefined ? '—' : `${time.toFixed(time < 10 ? 1 : 0)} ${t('SpeedTester.Ms')}`

  return (
    <section className='box speed-box' aria-label={t('SpeedTest')}>
      <h2>{t('SpeedTest')}</h2>
      <small>{t('SpeedTester.Hint')}</small>
      <div className='dial-box'>
        <Dial speed={found.speed} />
        <div className='dial-speed' role={phase === 'done' ? 'status' : undefined}>
          <b>{phase === 'download' || phase === 'done' ? speedText(found.speed) : '—'}</b>
          {t('Mbps')}
        </div>
      </div>
      <Curve curve={found.curve} />
      {phase === 'failed' && (
        <p className='note note-bad' role='alert'>
          {t('SpeedTestError')}
        </p>
      )}
      <div className='dial-foot'>
        <div className='numbers'>
          <div>
            <b>{milliseconds(found.ping)}</b>
            {t('SpeedTester.Ping')}
          </div>
          <div>
            <b>{milliseconds(found.jitter)}</b>
            {t('SpeedTester.Jitter')}
          </div>
          <div>
            <b>{found.received ? formatSize(found.received) : '—'}</b>
            {t('SpeedTester.Loaded')}
          </div>
        </div>
        <button
          type='button'
          className={`button ${isRunning ? '' : 'button-main'}`}
          onClick={isRunning ? stop : () => void run()}
        >
          {t(isRunning ? 'Cancel' : phase === 'done' ? 'SpeedTester.Again' : 'SpeedTestRun')}
        </button>
      </div>
    </section>
  )
}

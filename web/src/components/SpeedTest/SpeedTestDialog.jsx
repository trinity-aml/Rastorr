import { Button, Dialog, IconButton, useMediaQuery } from '@material-ui/core'
import CloseIcon from '@material-ui/icons/Close'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { DURATION, measureDownload, measurePing } from 'utils/speedTest'
import { humanizeSize } from 'utils/Utils'

import Gauge from './Gauge'
import { Action, Curve, Figures, Header, Hint, Panel, paperStyle, Speed, Stage, StartButton } from './style'

const NOTHING = { ping: null, jitter: null, speed: 0, received: 0, curve: [] }

const speedText = speed => {
  if (speed >= 1000) return speed.toFixed(0)
  return speed.toFixed(speed >= 100 ? 1 : 2)
}

// The speed over the ten seconds, which also shows how much of them is over
const SpeedCurve = ({ curve }) => {
  const highest = Math.max(...curve.map(({ speed }) => speed), 1)
  const line = curve
    .map(({ time, speed }) => `${Math.min(time / DURATION, 1) * 100} ${40 - (speed / highest) * 36}`)
    .join('L')
  const last = Math.min((curve[curve.length - 1]?.time || 0) / DURATION, 1) * 100

  return (
    <Curve viewBox='0 0 100 40' preserveAspectRatio='none' aria-hidden>
      <line className='base' x1='0' x2='100' y1='40' y2='40' />
      {line && <path className='wash' d={`M0 40L${line}L${last} 40Z`} />}
      {line && <path className='line' d={`M0 40L${line}`} />}
    </Curve>
  )
}

// How fast this device can load from the server, which is what a film needs. The speed of the internet
// is another thing.
export default function SpeedTestDialog({ onClose }) {
  const { t } = useTranslation()
  const fullScreen = useMediaQuery('@media (max-width:600px)')
  // 'ready', 'ping', 'download', 'done' or 'failed'
  const [phase, setPhase] = useState('ready')
  const [found, setFound] = useState(NOTHING)
  const requestRef = useRef(null)
  useEffect(() => () => requestRef.current?.abort(), [])

  const isRunning = phase === 'ping' || phase === 'download'
  const update = changes => setFound(known => ({ ...known, ...changes }))

  const run = async () => {
    const request = new AbortController()
    requestRef.current = request
    setFound(NOTHING)
    setPhase('ping')
    try {
      update(await measurePing(request.signal))
      if (request.signal.aborted) return
      setPhase('download')
      const { speed, received } = await measureDownload(request.signal, progress => {
        if (request.signal.aborted) return
        setFound(known => ({
          ...known,
          speed: progress.speed,
          received: progress.received,
          curve: [...known.curve, { time: progress.time, speed: progress.speed }],
        }))
      })
      if (request.signal.aborted) return
      update({ speed, received })
      setPhase('done')
    } catch {
      if (!request.signal.aborted) setPhase('failed')
    }
  }

  const stop = () => {
    requestRef.current?.abort()
    setFound(NOTHING)
    setPhase('ready')
  }

  const milliseconds = time => (time === null ? '—' : `${time.toFixed(time < 10 ? 1 : 0)} ${t('SpeedTester.Ms')}`)
  const figures = [
    { name: t('SpeedTester.Ping'), value: milliseconds(found.ping) },
    { name: t('SpeedTester.Jitter'), value: milliseconds(found.jitter) },
    { name: t('SpeedTester.Loaded'), value: humanizeSize(found.received) || '—' },
  ]

  return (
    <Dialog
      open
      onClose={onClose}
      fullScreen={fullScreen}
      maxWidth='sm'
      fullWidth
      aria-labelledby='speed-test-title'
      PaperProps={{ style: paperStyle }}
    >
      <Header>
        <h2 id='speed-test-title'>{t('SpeedTest')}</h2>
        <IconButton color='inherit' onClick={onClose} aria-label={t('Close')} title={t('Close')}>
          <CloseIcon />
        </IconButton>
      </Header>

      <Panel>
        <Figures>
          {figures.map(({ name, value }) => (
            <div key={name}>
              <dt>{name}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </Figures>

        <Stage>
          {phase === 'ready' || phase === 'failed' ? (
            <StartButton type='button' onClick={run}>
              {t('SpeedTestRun')}
            </StartButton>
          ) : (
            <>
              <Gauge speed={found.speed} />
              <Speed role={phase === 'done' ? 'status' : undefined}>
                <strong>{phase === 'ping' ? '…' : speedText(found.speed)}</strong>
                <span>{t('Mbps')}</span>
              </Speed>
            </>
          )}
        </Stage>

        <SpeedCurve curve={found.curve} />

        <Action>
          {phase === 'failed' && <div role='alert'>{t('SpeedTestError')}</div>}
          {isRunning && (
            <Button onClick={stop} color='inherit' variant='outlined'>
              {t('Cancel')}
            </Button>
          )}
          {phase === 'done' && (
            <Button onClick={run} color='inherit' variant='outlined'>
              {t('SpeedTester.Again')}
            </Button>
          )}
        </Action>

        <Hint>{t('SpeedTester.Hint')}</Hint>
      </Panel>
    </Dialog>
  )
}

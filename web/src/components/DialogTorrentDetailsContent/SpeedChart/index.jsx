import { memo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import Measure from 'react-measure'
import { axisEnd, SPAN, withoutGaps } from 'utils/speedHistory'
import { humanizeSpeed } from 'utils/Utils'

import { Card, LineKey, Plot, Tooltip } from './style'

const HEIGHT = 130
// Room for the speeds on the left, the minutes below, and half a dot
const LEFT = 76
const BOTTOM = 20
const TOP = 8
const RIGHT = 6
const LINES = [
  { line: 'down', name: 'DownloadSpeed' },
  { line: 'up', name: 'UploadSpeed' },
]
const MINUTES = [3, 2, 1, 0]
// One press of an arrow key
const STEP = 1 / 60

// The speeds of the last minutes. `bitRate` of the film in bits per second is what the download needs to
// keep up with, 0 if it is not known.
const SpeedChart = ({ history, bitRate = 0 }) => {
  const { t } = useTranslation()
  const [width, setWidth] = useState(0)
  // where the reader points, from 0 to 1 of the time shown
  const [pointed, setPointed] = useState(null)
  if (!history.length) return null

  const speedText = speed => humanizeSpeed(speed) || `0 ${t('bps')}`
  const latest = history[history.length - 1]
  const highest = Math.max(...history.map(({ down, up }) => Math.max(down, up) * 8), bitRate)
  const end = axisEnd(highest)
  const plotWidth = Math.max(width - LEFT - RIGHT, 0)
  const bottom = TOP + HEIGHT
  const xOf = time => LEFT + (1 - (latest.time - time) / SPAN) * plotWidth
  const yOf = bits => bottom - (bits / end) * HEIGHT
  const pathOf = (samples, line) =>
    samples.map((sample, index) => `${index ? 'L' : 'M'}${xOf(sample.time)} ${yOf(sample[line] * 8)}`).join('')
  const parts = withoutGaps(history)

  const pointedTime = latest.time - (1 - pointed) * SPAN
  const shown =
    pointed === null
      ? null
      : history.reduce((best, sample) =>
          Math.abs(sample.time - pointedTime) < Math.abs(best.time - pointedTime) ? sample : best,
        )
  const secondsAgo = sample => Math.round((latest.time - sample.time) / 1000)
  const agoText = sample => (secondsAgo(sample) ? t('SecondsAgo', { number: secondsAgo(sample) }) : t('Now'))
  const described = shown || latest
  const position = 0 - secondsAgo(described)

  const point = ({ currentTarget, clientX }) => {
    const x = clientX - currentTarget.getBoundingClientRect().left
    setPointed(Math.min(Math.max((x - LEFT) / plotWidth, 0), 1))
  }
  const move = event => {
    const step = { ArrowLeft: -STEP, ArrowRight: STEP }[event.key]
    if (!step) return
    event.preventDefault()
    setPointed(Math.min(Math.max((pointed ?? 1) + step, 0), 1))
  }

  return (
    <Card>
      <figcaption>
        <strong>{t('SpeedChart')}</strong>
        {LINES.map(({ line, name }) => (
          <span key={line}>
            <LineKey line={line} />
            {t(name)}
          </span>
        ))}
      </figcaption>

      <Measure bounds onResize={({ bounds }) => setWidth(bounds?.width || 0)}>
        {({ measureRef }) => (
          <Plot
            ref={measureRef}
            role='slider'
            tabIndex={0}
            aria-label={t('SpeedChart')}
            aria-valuemin={-SPAN / 1000}
            aria-valuemax={0}
            aria-valuenow={position}
            aria-valuetext={[
              agoText(described),
              ...LINES.map(({ line, name }) => `${t(name)} ${speedText(described[line])}`),
            ].join(', ')}
            onPointerMove={point}
            onPointerDown={point}
            onPointerLeave={() => setPointed(null)}
            onBlur={() => setPointed(null)}
            onKeyDown={move}
          >
            <svg width={width} height={bottom + BOTTOM} aria-hidden>
              {[0, end / 2, end].map(bits => (
                <g key={bits}>
                  <line className='grid' x1={LEFT} x2={LEFT + plotWidth} y1={yOf(bits)} y2={yOf(bits)} />
                  <text x={LEFT - 8} y={yOf(bits) + 4} textAnchor='end'>
                    {bits ? humanizeSpeed(bits / 8) : 0}
                  </text>
                </g>
              ))}
              {MINUTES.map(minutes => (
                <text
                  key={minutes}
                  x={xOf(latest.time - minutes * 60 * 1000)}
                  y={bottom + 16}
                  textAnchor={minutes ? 'middle' : 'end'}
                >
                  {minutes ? t('MinutesAgo', { number: minutes }) : t('Now')}
                </text>
              ))}

              {bitRate > 0 && (
                <line className='bitrate' x1={LEFT} x2={LEFT + plotWidth} y1={yOf(bitRate)} y2={yOf(bitRate)} />
              )}
              {parts.map(samples => (
                <path
                  key={samples[0].time}
                  className='wash'
                  d={`${pathOf(samples, 'down')}V${bottom}H${xOf(samples[0].time)}Z`}
                />
              ))}
              {/* a line of no length is a dot */}
              {[...LINES].reverse().map(({ line }) => (
                <path
                  key={line}
                  className={`line ${line}`}
                  d={parts.map(samples => `${pathOf(samples, line)}h0`).join('')}
                />
              ))}
              {bitRate > 0 && (
                <text className='bitrate-name' x={LEFT + 6} y={yOf(bitRate) + (yOf(bitRate) < TOP + 16 ? 14 : -5)}>
                  {`${t('BitRate')} ${humanizeSpeed(bitRate / 8)}`}
                </text>
              )}

              {shown && <line className='crosshair' x1={xOf(shown.time)} x2={xOf(shown.time)} y1={TOP} y2={bottom} />}
              {[...LINES].reverse().map(({ line }) => (
                <circle
                  key={line}
                  className={`dot dot-${line}`}
                  cx={xOf(described.time)}
                  cy={yOf(described[line] * 8)}
                  r={5}
                />
              ))}
            </svg>

            {shown && (
              <Tooltip
                style={
                  xOf(shown.time) > LEFT + plotWidth / 2
                    ? { right: width - xOf(shown.time) + 10 }
                    : { left: xOf(shown.time) + 10 }
                }
              >
                <div>{agoText(shown)}</div>
                {LINES.map(({ line, name }) => (
                  <div key={line}>
                    <LineKey line={line} />
                    <strong>{speedText(shown[line])}</strong> {t(name)}
                  </div>
                ))}
                {bitRate > 0 && (
                  <div>
                    <strong>{humanizeSpeed(bitRate / 8)}</strong> {t('BitRate')}
                  </div>
                )}
              </Tooltip>
            )}
          </Plot>
        )}
      </Measure>
    </Card>
  )
}

// The dialog around it is drawn ten times a second
export default memo(SpeedChart)

import { GaugeSvg } from './style'

// The speeds on the dial. They are equally far from each other, so that slow connections have room too.
const MARKS = [0, 5, 10, 50, 100, 250, 500, 1000, 2500]
// Degrees from the top to either end
const HALF = 135
const CENTER = 160
const RADIUS = 136
const LABELS = 104

// Where a speed in megabits per second is on the dial, from 0 to 1
export const shareOf = speed => {
  const next = MARKS.findIndex(mark => mark > speed)
  if (next < 0) return 1
  if (!next) return 0
  const [from, to] = [MARKS[next - 1], MARKS[next]]
  return (next - 1 + (speed - from) / (to - from)) / (MARKS.length - 1)
}

const pointAt = (share, radius) => {
  const angle = ((share * 2 - 1) * HALF * Math.PI) / 180
  return [CENTER + radius * Math.sin(angle), CENTER - radius * Math.cos(angle)]
}

const [start, end] = [pointAt(0, RADIUS), pointAt(1, RADIUS)]
const ARC = `M${start}A${RADIUS} ${RADIUS} 0 1 1 ${end}`

export default function Gauge({ speed }) {
  const share = shareOf(speed)

  return (
    <GaugeSvg viewBox='0 0 320 262' aria-hidden>
      <defs>
        <linearGradient id='speed-arc' x1='0' x2='1'>
          <stop offset='0' stopColor='#00d68f' />
          <stop offset='1' stopColor='#29c5ff' />
        </linearGradient>
        <linearGradient id='speed-needle' x1='0' y1='0' x2='0' y2='1'>
          <stop offset='0' stopColor='#fff' />
          <stop offset='1' stopColor='#fff' stopOpacity='0' />
        </linearGradient>
      </defs>

      <path className='track' d={ARC} />
      <path className='arc' d={ARC} pathLength={100} style={{ strokeDashoffset: 100 - share * 100 }} />

      {MARKS.map((mark, index) => {
        const [x, y] = pointAt(index / (MARKS.length - 1), LABELS)
        return (
          <text key={mark} x={x} y={y + 5} className={speed >= mark && speed > 0 ? 'reached' : ''}>
            {mark}
          </text>
        )
      })}

      <path
        className='needle'
        d={`M${CENTER - 2} ${CENTER - 84}h4l4 78h-12z`}
        style={{ transform: `rotate(${(share * 2 - 1) * HALF}deg)` }}
      />
    </GaugeSvg>
  )
}

import { brand } from '~/brand'

// The sign of the program: pieces of a torrent and "play" make an R. `design/icons.py` makes the icons in `public/` of it.
export const Mark = ({ size }: { size?: number }) => (
  <svg viewBox='0 0 48 48' width={size} height={size} role='img' aria-label={brand.name}>
    <rect width='48' height='48' rx='13' fill='var(--accent)' />
    <g fill='var(--on)'>
      <rect x='9.4' y='8.9' width='7.6' height='7.6' rx='2' />
      <rect x='9.4' y='20.2' width='7.6' height='7.6' rx='2' />
      <rect x='9.4' y='31.5' width='7.6' height='7.6' rx='2' />
      <path d='M20.8 11.400a2.5 2.5 0 0 1 3.75-2.170l12.5 7.250a2.5 2.5 0 0 1 0 4.320l-12.5 7.250a2.5 2.5 0 0 1-3.75-2.170z' />
      <path d='M27 30.700l5.9-3.4 5.5 8.400a2.2 2.2 0 0 1-1.84 3.400h-3.200a2.2 2.2 0 0 1-1.84-1z' />
    </g>
  </svg>
)

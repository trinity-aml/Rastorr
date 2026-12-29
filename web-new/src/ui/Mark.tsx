import { brand } from '~/brand'

// The sign of the program
export const Mark = () => (
  <svg viewBox='0 0 38 38' role='img' aria-label={brand.name}>
    <rect width='38' height='38' rx='11' fill='var(--accent)' />
    <path d='M15 11.500v15l12-7.500z' fill='var(--on)' />
  </svg>
)

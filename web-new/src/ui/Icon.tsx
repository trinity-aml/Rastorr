import type { ReactNode } from 'react'

const ICONS = {
  play: <path d='M8 5.5v13l10.5-6.5z' fill='currentColor' />,
  pause: <path d='M9 6v12M15 6v12' strokeWidth='3' />,
  library: (
    <>
      <rect x='3.5' y='4' width='7' height='16' rx='1.5' />
      <rect x='13.5' y='4' width='7' height='16' rx='1.5' />
    </>
  ),
  search: (
    <>
      <circle cx='11' cy='11' r='6.5' />
      <path d='m16 16 4.5 4.5' />
    </>
  ),
  plus: <path d='M12 5v14M5 12h14' />,
  close: <path d='m6 6 12 12M18 6 6 18' />,
  server: <path d='M4 18a8.5 8.5 0 1 1 16 0M12 15l4-5' />,
  settings: (
    <>
      <path d='M4 7h9M17 7h3M4 17h3M11 17h9' />
      <circle cx='15' cy='7' r='2' />
      <circle cx='9' cy='17' r='2' />
    </>
  ),
  newest: <path d='M7 5v14m0 0-3-3m3 3 3-3M13 7h7M13 12h5M13 17h3' />,
  byName: <path d='M7 5v14m0 0-3-3m3 3 3-3M13 10l3-6 3 6M14 8h4M13.500 14h5.500l-5.500 6h5.500' />,
  check: <path d='m4 12 5 5L20 6' />,
  playlist: <path d='M4 6h12M4 11h12M4 16h7M16 14v6l4.500-3z' />,
  back: <path d='m14 5-7 7 7 7' />,
  next: <path d='m10 5 7 7-7 7' />,
  down: <path d='m5 9 7 7 7-7' />,
  more: <path d='M5 12h.01M12 12h.01M19 12h.01' strokeWidth='3.2' />,
  info: (
    <>
      <circle cx='12' cy='12' r='8.500' />
      <path d='M12 11v5M12 8h.01' />
    </>
  ),
  copy: (
    <>
      <rect x='8.500' y='8.500' width='11' height='11' rx='2' />
      <path d='M15 5.500H6.500a2 2 0 0 0-2 2V15' />
    </>
  ),
  edit: <path d='M4 20h4L19 9l-4-4L4 16zM13 7l4 4' />,
  trash: <path d='M4.500 7h15M9.500 7V4.500h5V7M6.500 7l1 12.500h9l1-12.500M10 11v5M14 11v5' />,
  drop: <path d='M5 12a7 7 0 1 0 2.300-5.200L5 9M5 4.500V9h4.500' />,
  eye: (
    <>
      <path d='M2.500 12Q7 5.500 12 5.500t9.500 6.500Q17 18.500 12 18.500T2.500 12z' />
      <circle cx='12' cy='12' r='2.800' />
    </>
  ),
  eyeOff: (
    <path d='M4 4l16 16M9.500 5.900A9 9 0 0 1 12 5.500q5 0 9.500 6.500-1.200 1.800-2.700 3.200M15 17.900q-1.500.600-3 .600-5 0-9.500-6.500 1.700-2.500 3.700-4.100' />
  ),
  open: (
    <path d='M13.500 4.500h6v6M19.500 4.500l-8.500 8.500M10 6H6.500a2 2 0 0 0-2 2v9.500a2 2 0 0 0 2 2H16a2 2 0 0 0 2-2V14' />
  ),
  download: <path d='M12 4.500v11m0 0-4.500-4.500m4.500 4.500 4.500-4.500M5 19.500h14' />,
  upload: <path d='M12 15.500v-11m0 0L7.500 9M12 4.500 16.500 9M5 19.500h14' />,
  bolt: <path d='M13 3.500 5.500 13.500H11L10 20.500l8-10.500h-5.500z' />,
  folder: (
    <path d='M3.500 18V6.500a1.500 1.500 0 0 1 1.500-1.500h4l2 2.500h8a1.500 1.500 0 0 1 1.500 1.500v9a1.500 1.500 0 0 1-1.500 1.500H5A1.500 1.500 0 0 1 3.500 18z' />
  ),
  file: <path d='M6 4h8l4.500 4.500V20H6zM13.500 4v5h5' />,
  magnet: (
    <path d='M5 4.500h4.500V13a2.500 2.500 0 0 0 5 0V4.500H19V13a7 7 0 0 1-14 0zM5 8.500h4.500M14.500 8.500H19' />
  ),
  power: <path d='M12 4v8M7 6.800a7.500 7.500 0 1 0 10 0' />,
  log: <path d='M5 6h14M5 10.500h14M5 15h9M5 19.500h6' />,
  back10: <path d='M5 12a7.500 7.500 0 1 0 2.500-5.500L5 8.500M5 4v4.500h4.500' />,
  forward10: <path d='M19 12a7.500 7.500 0 1 1-2.500-5.500L19 8.500M19 4v4.500h-4.500' />,
  volume: <path d='M4 10v4h3.500L12 18V6L7.500 10zM15.500 9a4 4 0 0 1 0 6M18 6.500a8 8 0 0 1 0 11' />,
  muted: <path d='M4 10v4h3.500L12 18V6L7.500 10zM16 9.500l5 5M21 9.500l-5 5' />,
  sound: (
    <>
      <path d='M9 18V6l10-2v12' />
      <circle cx='6.500' cy='18' r='2.500' />
      <circle cx='16.500' cy='16' r='2.500' />
    </>
  ),
  subtitles: (
    <>
      <rect x='3.500' y='5.500' width='17' height='13' rx='2.500' />
      <path d='M7 14.500h5M15 14.500h2M7 11h2M12 11h5' />
    </>
  ),
  cast: <path d='M4 8V6.500h16v11h-6M4 12a6 6 0 0 1 6 6M4 16a2 2 0 0 1 2 2' />,
  fullscreen: <path d='M4 9V4.500h5M20 9V4.500h-5M4 15v4.500h5M20 15v4.500h-5' />,
  exitFullscreen: <path d='M9 4.500V9H4M15 4.500V9h5M9 19.500V15H4M15 19.500V15h5' />,
  rising: <path d='M12 20V5m-6 6l6-6 6 6' />,
  falling: <path d='M12 4v15m-6-6l6 6 6-6' />,
  nextFile: <path d='M6 5.5v13l9-6.5zM18 6v12' fill='currentColor' />,
  small: <path d='M20 13.500v5.500H4V5h9.500M20 4l-7 7m0-5v5h5' />,
  pictureInPicture: (
    <>
      <path d='M20 11V6.500a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h4' />
      <rect x='13' y='13.500' width='8' height='6' rx='1.200' fill='currentColor' />
    </>
  ),
  share: <path d='M12 14.500V3.500m0 0L8 7.500m4-4 4 4M8 10.500H6v9.500h12v-9.500h-2' />,
} satisfies Record<string, ReactNode>

export type IconName = keyof typeof ICONS

export const Icon = ({ name }: { name: IconName }) => (
  <svg className='icon' viewBox='0 0 24 24' aria-hidden='true'>
    {ICONS[name]}
  </svg>
)

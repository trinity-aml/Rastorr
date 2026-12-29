const matches = (query: string) => {
  try {
    return Boolean(window.matchMedia?.(query).matches)
  } catch {
    return false
  }
}

// Whether the page runs as an installed app
export const isStandalone = () =>
  matches('(display-mode: standalone)') || (navigator as { standalone?: boolean }).standalone === true

const touchesMac = () => navigator.userAgent.includes('Macintosh') && navigator.maxTouchPoints > 1

// An iPad says that it is a Mac
export const isIOS = () => /iPad|iPhone|iPod/.test(navigator.userAgent) || touchesMac()
export const isMacOS = () => navigator.userAgent.includes('Macintosh') && !isIOS()
export const isApple = () => isIOS() || isMacOS()

// TVs and phones have Linux too, but no X11
export const isAndroid = () => /Android/.test(navigator.userAgent)
export const isLinuxDesktop = () => /X11;.*Linux/.test(navigator.userAgent)
export const isDesktop = () =>
  !/Android|webOS|iPhone|iPad|iPod|BlackBerry|IEMobile|Opera Mini/i.test(navigator.userAgent) && !touchesMac()

// Seconds as HH:MM:SS
export const formatTime = seconds => {
  if (!Number.isFinite(seconds)) return '00:00:00'
  const parts = [seconds / 3600, (seconds % 3600) / 60, seconds % 60]
  return parts.map(part => String(Math.floor(part)).padStart(2, '0')).join(':')
}

// The same without what is not needed: 1:02:03 or 2:03
export const shortTime = seconds => formatTime(seconds).replace(/^0(?:0:0?)?/, '')

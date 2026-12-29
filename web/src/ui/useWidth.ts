import { useCallback, useState } from 'react'

// The width and the height of an element, also when they change
export const useWidth = <T extends HTMLElement>() => {
  const [width, setWidth] = useState(0)
  const [height, setHeight] = useState(0)
  const ref = useCallback((element: T | null) => {
    if (!element) return undefined
    const measure = () => {
      setWidth(Math.floor(element.clientWidth))
      setHeight(Math.floor(element.clientHeight))
    }
    measure()
    if (typeof ResizeObserver === 'undefined') {
      // browsers of older TVs
      window.addEventListener('resize', measure)
      return () => window.removeEventListener('resize', measure)
    }
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  return [ref, width, height] as const
}

import { useEffect } from 'react'

import { adding } from '~/features/library/actions'

const hasFiles = (event: DragEvent) => Boolean(event.dataTransfer?.types.includes('Files'))

// .torrent files can be dropped anywhere in the page
export const useDroppedFiles = () => {
  useEffect(() => {
    const over = (event: DragEvent) => {
      if (hasFiles(event)) event.preventDefault()
    }
    const drop = (event: DragEvent) => {
      if (!hasFiles(event)) return
      // or the browser would open the file
      event.preventDefault()
      const files = [...(event.dataTransfer?.files || [])].filter(({ name }) => /\.torrent$/i.test(name))
      if (files.length) adding.set({ files })
    }
    document.addEventListener('dragover', over)
    document.addEventListener('drop', drop)
    return () => {
      document.removeEventListener('dragover', over)
      document.removeEventListener('drop', drop)
    }
  }, [])
}

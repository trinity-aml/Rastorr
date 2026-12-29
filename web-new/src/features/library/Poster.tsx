import { useState } from 'react'

import { Icon } from '~/ui/Icon'

// Without a picture, or when it is gone, there is the title.
export const Poster = ({ src, title }: { src?: string; title: string }) => {
  const [failed, setFailed] = useState('')
  return src && src !== failed ? (
    <img src={src} alt='' loading='lazy' decoding='async' onError={() => setFailed(src)} />
  ) : (
    <span className='no-poster'>
      <Icon name='library' />
      <span>{title}</span>
    </span>
  )
}

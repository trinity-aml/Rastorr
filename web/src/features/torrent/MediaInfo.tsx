import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'

import { get, urls } from '~/lib/api'
import { describeMedia, type Probe, type Track } from '~/lib/mediaInfo'
import { Dialog } from '~/ui/Dialog'
import { Spinner } from '~/ui/parts'

// Whether the server can tell what is in a file: that needs ffprobe.
export const useHasMediaInfo = () =>
  useQuery({
    queryKey: ['mediaInfoStatus'],
    queryFn: async () => Boolean((await get<{ available?: boolean }>(urls.mediaInfoStatus())).available),
    staleTime: Infinity,
  }).data || false

const Tracks = ({ title, tracks }: { title: string; tracks: Track[] }) => {
  const { t } = useTranslation()
  if (!tracks.length) return null
  return (
    <section className='tracks'>
      <h3>{title}</h3>
      {tracks.map((track, index) => (
        <p key={index}>
          {track.name || `${title} ${index + 1}`}
          {track.isDefault && tracks.length > 1 && <span className='badge'>{t('MediaInfo.Default')}</span>}
          {track.isForced && <span className='badge'>{t('MediaInfo.Forced')}</span>}
          <small>{track.details}</small>
        </p>
      ))}
    </section>
  )
}

interface Props {
  hash: string
  file: number
  title: string
  onClose: () => void
}

// The tracks of a file. The server has to load its beginning for that, so it can take a while.
export const MediaInfo = ({ hash, file, title, onClose }: Props) => {
  const { t } = useTranslation()
  const { data, error } = useQuery({
    queryKey: ['mediaInfo', hash, file],
    queryFn: async ({ signal }) => describeMedia(await get<Probe>(urls.mediaInfo(hash, file), undefined, signal)),
    staleTime: Infinity,
    retry: false,
  })

  return (
    <Dialog title={title} onClose={onClose}>
      {error ? (
        <p className='note note-bad' role='alert'>
          {error.message || t('Error')}
        </p>
      ) : !data ? (
        <Spinner />
      ) : (
        <>
          <p>{data.file.join(' · ')}</p>
          <Tracks title={t('MediaInfo.Video')} tracks={data.video} />
          <Tracks title={t('MediaInfo.Audio')} tracks={data.audio} />
          <Tracks title={t('MediaInfo.Subtitles')} tracks={data.subtitles} />
        </>
      )}
    </Dialog>
  )
}

import {
  Button,
  Chip,
  CircularProgress,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Typography,
} from '@material-ui/core'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { mediaInfoHost, mediaInfoStatusHost } from 'utils/Hosts'
import { describeMedia } from 'utils/mediaInfo'

// It does not change while the server runs
let status

// Whether the server can tell what is in a file: that needs ffprobe.
export const useHasMediaInfo = () => {
  const [isAvailable, setIsAvailable] = useState(false)

  useEffect(() => {
    let isActive = true
    status ||= fetch(mediaInfoStatusHost())
      .then(answer => answer.json())
      .then(({ available }) => Boolean(available))
    status
      .then(found => isActive && setIsAvailable(found))
      .catch(() => {
        status = null
      })
    return () => {
      isActive = false
    }
  }, [])

  return isAvailable
}

const Tracks = ({ title, tracks }) => {
  const { t } = useTranslation()
  if (!tracks.length) return null

  return (
    <section style={{ marginTop: 16 }}>
      <Typography variant='subtitle2' color='textSecondary'>
        {title}
      </Typography>
      {tracks.map((track, index) => (
        // eslint-disable-next-line react/no-array-index-key
        <div key={index} style={{ marginTop: 6 }}>
          <Typography variant='body1'>
            {track.name || `${title} ${index + 1}`}{' '}
            {track.isDefault && tracks.length > 1 && <Chip size='small' label={t('MediaInfo.Default')} />}{' '}
            {track.isForced && <Chip size='small' label={t('MediaInfo.Forced')} />}
          </Typography>
          <Typography variant='body2' color='textSecondary'>
            {track.details}
          </Typography>
        </div>
      ))}
    </section>
  )
}

// The tracks of a file. The server has to load its beginning for that, so it can take a while.
export default function MediaInfo({ hash, fileId, title, onClose }) {
  const { t } = useTranslation()
  const [info, setInfo] = useState(null)
  const [error, setError] = useState('')

  useEffect(() => {
    const request = new AbortController()
    fetch(mediaInfoHost(hash, fileId), { signal: request.signal })
      .then(async answer => {
        const found = await answer.json()
        if (!answer.ok) throw new Error(found.error)
        setInfo(describeMedia(found))
      })
      .catch(({ name, message }) => {
        if (name !== 'AbortError') setError(message || t('Error'))
      })
    return () => request.abort()
  }, [hash, fileId, t])

  return (
    <Dialog open onClose={onClose} fullWidth maxWidth='sm'>
      <DialogTitle style={{ overflowWrap: 'anywhere' }}>{title}</DialogTitle>
      <DialogContent dividers>
        {error ? (
          <Typography color='error'>{error}</Typography>
        ) : !info ? (
          <div role='status' aria-label={t('Loading')} style={{ display: 'grid', placeItems: 'center', height: 120 }}>
            <CircularProgress color='secondary' />
          </div>
        ) : (
          <>
            <Typography variant='body1'>{info.file.join(' · ')}</Typography>
            <Tracks title={t('MediaInfo.Video')} tracks={info.video} />
            <Tracks title={t('MediaInfo.Audio')} tracks={info.audio} />
            <Tracks title={t('MediaInfo.Subtitles')} tracks={info.subtitles} />
          </>
        )}
      </DialogContent>
      <DialogActions>
        <Button onClick={onClose} color='secondary' variant='outlined'>
          {t('Close')}
        </Button>
      </DialogActions>
    </Dialog>
  )
}

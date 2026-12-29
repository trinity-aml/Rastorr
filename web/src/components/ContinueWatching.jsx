import {
  Avatar,
  Badge,
  IconButton,
  List,
  ListItem,
  ListItemAvatar,
  ListItemSecondaryAction,
  ListItemText,
  ListSubheader,
  Popover,
} from '@material-ui/core'
import CloseIcon from '@material-ui/icons/Close'
import HistoryIcon from '@material-ui/icons/History'
import MovieIcon from '@material-ui/icons/Movie'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useGStreamerRuntime } from 'utils/GStreamer'
import { shortTime } from 'utils/time'
import { episodeCode, playerOf } from 'utils/torrentFiles'
import { setViewed } from 'utils/viewed'

import { HeaderToggle } from './App/style'
import VideoPlayer from './VideoPlayer'

const MOST = 10

// A button of the header with what was not watched to the end. There is no button without that.
export default function ContinueWatching({ unfinished }) {
  const { t } = useTranslation()
  const gstRuntime = useGStreamerRuntime()
  const [anchor, setAnchor] = useState(null)
  const [playing, setPlaying] = useState(null)
  const close = () => setAnchor(null)

  const play = ({ torrent, file }) => {
    close()
    const { key, ...player } = playerOf(torrent.hash, file, gstRuntime)
    const title = [torrent.title || torrent.name, episodeCode(file.path)].filter(Boolean).join(' · ')
    setPlaying({ ...player, hash: torrent.hash, fileId: file.id, title })
  }

  return (
    <>
      {unfinished.length > 0 && (
        <HeaderToggle
          as='button'
          type='button'
          title={t('ContinueWatching')}
          aria-label={t('ContinueWatching')}
          aria-haspopup='dialog'
          onClick={event => setAnchor(event.currentTarget)}
        >
          <Badge badgeContent={unfinished.length} color='error' overlap='circular'>
            <HistoryIcon />
          </Badge>
        </HeaderToggle>
      )}

      <Popover
        anchorEl={anchor}
        open={Boolean(anchor) && unfinished.length > 0}
        onClose={close}
        anchorOrigin={{ vertical: 'bottom', horizontal: 'right' }}
        transformOrigin={{ vertical: 'top', horizontal: 'right' }}
        PaperProps={{ style: { width: 420, maxWidth: 'calc(100vw - 32px)' } }}
      >
        <List dense subheader={<ListSubheader disableSticky>{t('ContinueWatching')}</ListSubheader>}>
          {unfinished.slice(0, MOST).map(entry => {
            const { torrent, file, position } = entry
            return (
              <ListItem key={torrent.hash} button onClick={() => play(entry)}>
                <ListItemAvatar>
                  <Avatar variant='rounded' src={torrent.poster || undefined} alt=''>
                    <MovieIcon />
                  </Avatar>
                </ListItemAvatar>
                <ListItemText
                  primary={torrent.title || torrent.name}
                  primaryTypographyProps={{ noWrap: true }}
                  secondary={[episodeCode(file.path), shortTime(position)].filter(Boolean).join(' · ')}
                />
                <ListItemSecondaryAction>
                  <IconButton
                    edge='end'
                    size='small'
                    title={t('RemoveFromList')}
                    aria-label={t('RemoveFromList')}
                    // it stays marked as viewed
                    onClick={() => setViewed(torrent.hash, file.id)}
                  >
                    <CloseIcon />
                  </IconButton>
                </ListItemSecondaryAction>
              </ListItem>
            )
          })}
        </List>
      </Popover>

      {playing && (
        <VideoPlayer
          key={`${playing.hash}:${playing.fileId}`}
          {...playing}
          initiallyOpen
          showTrigger={false}
          onClose={() => setPlaying(null)}
          onNotSupported={() => setPlaying(null)}
        />
      )}
    </>
  )
}

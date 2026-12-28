import { Button, Menu, MenuItem } from '@material-ui/core'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { playlistLink, playlistPlayers } from 'utils/ExternalPlayers'

// Plays the first of `files` and goes on with the others, in another program.
export default function PlayFromHere({ hash, name, files, mediaBase }) {
  const { t } = useTranslation()
  const [anchor, setAnchor] = useState(null)
  const close = () => setAnchor(null)

  return (
    <>
      <Button
        onClick={event => setAnchor(event.currentTarget)}
        aria-haspopup='menu'
        variant='outlined'
        color='primary'
        size='small'
      >
        {t('PlayFromHere')}
      </Button>

      <Menu anchorEl={anchor} open={Boolean(anchor)} onClose={close}>
        {anchor &&
          playlistPlayers({ hash, name, files, base: mediaBase }).map(player => (
            <MenuItem key={player.name} component='a' href={player.href} onClick={close}>
              {player.name}
            </MenuItem>
          ))}
        <MenuItem component='a' href={playlistLink(hash, name, files[0].id)} onClick={close}>
          {t('DownloadPlaylist')}
        </MenuItem>
      </Menu>
    </>
  )
}

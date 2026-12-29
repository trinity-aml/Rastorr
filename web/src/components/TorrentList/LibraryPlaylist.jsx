import { IconButton, Menu, MenuItem } from '@material-ui/core'
import PlaylistPlayIcon from '@material-ui/icons/PlaylistPlay'
import copy from 'copy-to-clipboard'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { linkPlayers } from 'utils/ExternalPlayers'
import { playlistAllHost } from 'utils/Hosts'
import { externalLink, useExternalMediaBase } from 'utils/MediaBase'

// The playlist of the torrents that the list shows. `category` is '' for those without one.
export const libraryPlaylistLink = (category, search) => {
  const query = new URLSearchParams()
  if (category !== 'all') query.set('category', category || 'uncategorized')
  if (search.trim()) query.set('search', search.trim())
  const text = query.toString()
  return `${playlistAllHost()}${text ? `?${text}` : ''}`
}

export default function LibraryPlaylist({ category, search }) {
  const { t } = useTranslation()
  const mediaBase = useExternalMediaBase()
  const [anchor, setAnchor] = useState(null)
  const close = () => setAnchor(null)
  const link = libraryPlaylistLink(category, search)

  return (
    <>
      <IconButton
        title={t('LibraryPlaylist')}
        aria-label={t('LibraryPlaylist')}
        aria-haspopup='menu'
        onClick={event => setAnchor(event.currentTarget)}
      >
        <PlaylistPlayIcon />
      </IconButton>

      <Menu anchorEl={anchor} open={Boolean(anchor)} onClose={close}>
        {linkPlayers(link, mediaBase).map(({ name, href }) => (
          <MenuItem key={name} component='a' href={href} onClick={close}>
            {name}
          </MenuItem>
        ))}
        <MenuItem component='a' href={link} onClick={close}>
          {t('DownloadPlaylist')}
        </MenuItem>
        <MenuItem
          onClick={() => {
            copy(externalLink(link, mediaBase).toString())
            close()
          }}
        >
          {t('CopyLink')}
        </MenuItem>
      </Menu>
    </>
  )
}

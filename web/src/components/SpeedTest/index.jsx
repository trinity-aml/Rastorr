import ListItem from '@material-ui/core/ListItem'
import ListItemIcon from '@material-ui/core/ListItemIcon'
import ListItemText from '@material-ui/core/ListItemText'
import SpeedIcon from '@material-ui/icons/Speed'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import SpeedTestDialog from './SpeedTestDialog'

export default function SpeedTest({ isOffline, isLoading }) {
  const { t } = useTranslation()
  const [isOpen, setIsOpen] = useState(false)

  return (
    <>
      <ListItem disabled={isOffline || isLoading} button onClick={() => setIsOpen(true)}>
        <ListItemIcon>
          <SpeedIcon />
        </ListItemIcon>
        <ListItemText primary={t('SpeedTest')} />
      </ListItem>

      {isOpen && <SpeedTestDialog onClose={() => setIsOpen(false)} />}
    </>
  )
}

import { Button, Dialog, DialogActions, DialogTitle, Typography } from '@material-ui/core'
import axios from 'axios'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { torrentsHost } from 'utils/Hosts'

// What can be done with several torrents at once. `selected` are their hashes.
export default function SelectionBar({ selected, onSelectAll, onDone }) {
  const { t } = useTranslation()
  const [isDeleting, setIsDeleting] = useState(false)
  const isEmpty = !selected.length

  const apply = action => {
    selected.forEach(hash => axios.post(torrentsHost(), { action, hash }).catch(() => {}))
    onDone()
  }

  return (
    <>
      <Typography style={{ flex: '1 1 auto' }}>{t('SelectedCount', { number: selected.length })}</Typography>
      <Button onClick={onSelectAll} variant='outlined'>
        {t('SelectAll')}
      </Button>
      <Button onClick={() => apply('drop')} disabled={isEmpty} variant='outlined'>
        {t('Drop')}
      </Button>
      <Button onClick={() => setIsDeleting(true)} disabled={isEmpty} variant='outlined'>
        {t('Delete')}
      </Button>
      <Button onClick={onDone} color='secondary' variant='contained'>
        {t('Cancel')}
      </Button>

      <Dialog open={isDeleting} onClose={() => setIsDeleting(false)}>
        <DialogTitle>{t('DeleteSelected?', { number: selected.length })}</DialogTitle>
        <DialogActions>
          <Button onClick={() => setIsDeleting(false)} color='secondary' variant='outlined'>
            {t('Cancel')}
          </Button>
          <Button onClick={() => apply('rem')} color='secondary' variant='contained' autoFocus>
            {t('Delete')}
          </Button>
        </DialogActions>
      </Dialog>
    </>
  )
}

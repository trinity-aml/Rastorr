import { FormControlLabel, FormHelperText, Switch } from '@material-ui/core'
import { useTranslation } from 'react-i18next'

// Whether a torrent stays in the list for good.
export default function SaveSwitch({ isSaved, onChange }) {
  const { t } = useTranslation()

  return (
    <div style={{ flex: '1 1 240px' }}>
      <FormControlLabel
        control={<Switch checked={isSaved} onChange={event => onChange(event.target.checked)} color='secondary' />}
        label={t('AddDialog.SaveToLibrary')}
      />
      {!isSaved && <FormHelperText style={{ margin: 0 }}>{t('AddDialog.SaveToLibraryHint')}</FormHelperText>}
    </div>
  )
}

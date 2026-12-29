import { Menu, MenuItem } from '@material-ui/core'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import useChangeLanguage from 'utils/useChangeLanguage'

import { HeaderToggle } from './App/style'

// Each by its own name, or nobody could find it
const LANGUAGES = {
  en: 'English',
  ru: 'Русский',
  ua: 'Українська',
  bg: 'Български',
  fr: 'Français',
  ro: 'Română',
  zh: '中文',
}

export default function LanguageMenu() {
  const { t } = useTranslation()
  const [current, change] = useChangeLanguage()
  const [anchor, setAnchor] = useState(null)
  const close = () => setAnchor(null)

  return (
    <>
      <HeaderToggle
        as='button'
        type='button'
        title={t('Language')}
        aria-label={t('Language')}
        aria-haspopup='menu'
        onClick={event => setAnchor(event.currentTarget)}
      >
        {current.toUpperCase()}
      </HeaderToggle>

      <Menu anchorEl={anchor} open={Boolean(anchor)} onClose={close}>
        {Object.entries(LANGUAGES).map(([language, name]) => (
          <MenuItem
            key={language}
            selected={language === current}
            onClick={() => {
              close()
              change(language)
            }}
          >
            {name}
          </MenuItem>
        ))}
      </Menu>
    </>
  )
}

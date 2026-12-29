import { useTranslation } from 'react-i18next'

import { LANGUAGES } from '~/i18n'
import { isDesktop, isLinuxDesktop } from '~/lib/platform'
import { COPY_LINK, PLAY_ACTION, playersOfSystem } from '~/lib/players'
import { useStored } from '~/lib/stored'
import { Toggle } from '~/ui/parts'
import { useTheme, type ThemeMode } from '~/ui/theme'
import { Row } from './Setting'

// These settings are kept by the browser and apply at once.

const THEMES: { id: ThemeMode; name: string }[] = [
  { id: 'auto', name: 'ThemeAuto' },
  { id: 'light', name: 'ThemeLight' },
  { id: 'dark', name: 'ThemeDark' },
]

export const Look = () => {
  const { t, i18n } = useTranslation()
  const { mode, setMode } = useTheme()
  return (
    <>
      <Row label={t('Theme')}>
        <select
          className='input input-choice'
          value={mode}
          onChange={event => setMode(event.target.value as ThemeMode)}
        >
          {THEMES.map(({ id, name }) => (
            <option key={id} value={id}>
              {t(name)}
            </option>
          ))}
        </select>
      </Row>
      <Row label={t('Language')}>
        <select
          className='input input-choice'
          value={i18n.language}
          onChange={event => void i18n.changeLanguage(event.target.value)}
        >
          {LANGUAGES.map(({ code, name }) => (
            <option key={code} value={code}>
              {name}
            </option>
          ))}
        </select>
      </Row>
      <p className='soft'>{t('OnlyThisBrowser')}</p>
    </>
  )
}

const PlayerSwitch = ({ setting, label, hint }: { setting: string; label: string; hint: string }) => {
  const { t } = useTranslation()
  const [isOn, setIsOn] = useStored(setting, false)
  return <Toggle label={t(label)} hint={t(hint)} isOn={isOn} onChange={setIsOn} />
}

const VlcButton = () => {
  const { t } = useTranslation()
  const [isVlcUsed] = useStored('isVlcUsed', false)
  const [isOn, setIsOn] = useStored('showQuickVlcButton', false)
  return (
    <Toggle
      label={t('SettingsDialog.ShowQuickVLCButton')}
      hint={t('SettingsDialog.ShowQuickVLCButtonHint')}
      isOn={isOn}
      isDisabled={!isVlcUsed}
      onChange={setIsOn}
    />
  )
}

// A browser on a computer may need help to find VLC
const VlcHelp = () => {
  const { t } = useTranslation()
  if (isLinuxDesktop()) {
    return (
      <p className='soft'>
        {t('SettingsDialog.UseVLCLinuxHint')} <code>xdg-mime default vlc.desktop x-scheme-handler/icyx</code>
      </p>
    )
  }
  if (!isDesktop()) return null
  return (
    <p className='soft'>
      {t('SettingsDialog.UseVLCDesktopHintPrefix')}{' '}
      <a href='https://github.com/northsea4/vlc-protocol' target='_blank' rel='noreferrer'>
        vlc-protocol-handler
      </a>
    </p>
  )
}

export const Players = () => {
  const { t } = useTranslation()
  const [action, setAction] = useStored<string>(PLAY_ACTION, '')
  return (
    <>
      <Row label={t('SettingsDialog.PlayAction')} hint={t('SettingsDialog.PlayActionHint')}>
        <select className='input input-choice' value={action} onChange={event => setAction(event.target.value)}>
          <option value=''>{t('SettingsDialog.PlayActionPage')}</option>
          {playersOfSystem().map(({ name }) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
          <option value={COPY_LINK}>{t('CopyLink')}</option>
        </select>
      </Row>
      {playersOfSystem().map(({ name, setting, label, hint }) => (
        <PlayerSwitch key={name} setting={setting} label={label} hint={hint} />
      ))}
      <VlcButton />
      <VlcHelp />
      <p className='soft'>{t('OnlyThisBrowser')}</p>
    </>
  )
}

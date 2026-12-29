import { FormControlLabel, FormGroup, FormHelperText, Switch, Link, MenuItem, TextField } from '@material-ui/core'
import { playersOfSystem } from 'utils/ExternalPlayers'
import { COPY_LINK } from 'utils/playAction'
import { isAndroid, isMacOS, isAppleDevice, isDesktop, isLinuxDesktop } from 'utils/Utils'
import { LINUX_VLC_SCHEME } from 'utils/Vlc'
import { useTranslation } from 'react-i18next'

import { SecondarySettingsContent, SettingSectionLabel } from './style'

export default function MobileAppSettings({
  playAction,
  setPlayAction,
  isVlcUsed,
  setIsVlcUsed,
  showQuickVlcButton,
  setShowQuickVlcButton,
  isInfuseUsed,
  setIsInfuseUsed,
  isSenPlayerUsed,
  setIsSenPlayerUsed,
  isIinaUsed,
  setIsIinaUsed,
  isMoventoUsed,
  setIsMoventoUsed,
  isVidHubUsed,
  setIsVidHubUsed,
}) {
  const { t } = useTranslation()
  const isMac = isMacOS()
  const isApple = isAppleDevice()
  const isDesktopPlatform = isDesktop()

  return (
    <SecondarySettingsContent>
      <SettingSectionLabel>{t('SettingsDialog.MobileAppSettings')}</SettingSectionLabel>
      <TextField
        select
        fullWidth
        margin='dense'
        variant='outlined'
        size='small'
        label={t('SettingsDialog.PlayAction')}
        helperText={t('SettingsDialog.PlayActionHint')}
        // an empty value is a choice too
        SelectProps={{ displayEmpty: true }}
        InputLabelProps={{ shrink: true }}
        value={playAction}
        onChange={event => setPlayAction(event.target.value)}
      >
        <MenuItem value=''>{t('SettingsDialog.PlayActionPage')}</MenuItem>
        {playersOfSystem().map(({ name }) => (
          <MenuItem key={name} value={name}>
            {name}
          </MenuItem>
        ))}
        <MenuItem value={COPY_LINK}>{t('CopyLink')}</MenuItem>
      </TextField>
      <FormGroup>
        <FormControlLabel
          control={<Switch checked={isVlcUsed} onChange={() => setIsVlcUsed(prev => !prev)} color='secondary' />}
          label={t('SettingsDialog.UseVLC')}
          labelPlacement='start'
        />
        <FormHelperText margin='none'>{t('SettingsDialog.UseVLCHint')}</FormHelperText>
        <FormControlLabel
          control={
            <Switch
              checked={showQuickVlcButton}
              disabled={!isVlcUsed}
              onChange={() => setShowQuickVlcButton(prev => !prev)}
              color='secondary'
            />
          }
          label={t('SettingsDialog.ShowQuickVLCButton')}
          labelPlacement='start'
        />
        <FormHelperText margin='none'>{t('SettingsDialog.ShowQuickVLCButtonHint')}</FormHelperText>
        {isLinuxDesktop() && (
          <FormHelperText margin='none'>
            {t('SettingsDialog.UseVLCLinuxHint')}{' '}
            <code style={{ userSelect: 'all' }}>
              {`xdg-mime default vlc.desktop x-scheme-handler/${LINUX_VLC_SCHEME}`}
            </code>
          </FormHelperText>
        )}
        {isDesktopPlatform && !isLinuxDesktop() && (
          <FormHelperText margin='none'>
            {t('SettingsDialog.UseVLCDesktopHintPrefix')}{' '}
            <Link
              href='https://github.com/northsea4/vlc-protocol'
              target='_blank'
              rel='noopener noreferrer'
              color='secondary'
            >
              vlc-protocol-handler
            </Link>
          </FormHelperText>
        )}
        {isApple && (
          <>
            <FormControlLabel
              control={
                <Switch checked={isInfuseUsed} onChange={() => setIsInfuseUsed(prev => !prev)} color='secondary' />
              }
              label={t('SettingsDialog.UseInfuse')}
              labelPlacement='start'
            />
            <FormHelperText margin='none'>{t('SettingsDialog.UseInfuseHint')}</FormHelperText>
          </>
        )}
        {isApple && (
          <>
            <FormControlLabel
              control={
                <Switch
                  checked={isSenPlayerUsed}
                  onChange={() => setIsSenPlayerUsed(prev => !prev)}
                  color='secondary'
                />
              }
              label={t('SettingsDialog.UseSenPlayer')}
              labelPlacement='start'
            />
            <FormHelperText margin='none'>{t('SettingsDialog.UseSenPlayerHint')}</FormHelperText>
          </>
        )}
        {isApple && (
          <>
            <FormControlLabel
              control={
                <Switch checked={isMoventoUsed} onChange={() => setIsMoventoUsed(prev => !prev)} color='secondary' />
              }
              label={t('SettingsDialog.UseMovento')}
              labelPlacement='start'
            />
            <FormHelperText margin='none'>{t('SettingsDialog.UseMoventoHint')}</FormHelperText>
          </>
        )}
        {(isApple || isAndroid()) && (
          <>
            <FormControlLabel
              control={
                <Switch checked={isVidHubUsed} onChange={() => setIsVidHubUsed(prev => !prev)} color='secondary' />
              }
              label={t('SettingsDialog.UseVidHub')}
              labelPlacement='start'
            />
            <FormHelperText margin='none'>{t('SettingsDialog.UseVidHubHint')}</FormHelperText>
          </>
        )}
        {isMac && (
          <>
            <FormControlLabel
              control={<Switch checked={isIinaUsed} onChange={() => setIsIinaUsed(prev => !prev)} color='secondary' />}
              label={t('SettingsDialog.UseIINA')}
              labelPlacement='start'
            />
            <FormHelperText margin='none'>{t('SettingsDialog.UseIINAHint')}</FormHelperText>
          </>
        )}
      </FormGroup>
    </SecondarySettingsContent>
  )
}

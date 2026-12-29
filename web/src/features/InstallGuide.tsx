import { useTranslation } from 'react-i18next'

import { brand } from '~/brand'
import { isIOS, isStandalone } from '~/lib/platform'
import { useStored } from '~/lib/stored'
import { Dialog } from '~/ui/Dialog'
import { Icon } from '~/ui/Icon'

// iOS does not offer to install a page by itself.
export const InstallGuide = () => {
  const { t } = useTranslation()
  const [isClosed, setIsClosed] = useStored('pwaNotificationIsClosed', false)
  if (isClosed || !isIOS() || isStandalone()) return null

  return (
    <Dialog
      title={t('PWAGuide.Header')}
      onClose={() => setIsClosed(true)}
      actions={
        <button type='button' className='button button-main' onClick={() => setIsClosed(true)}>
          {t('OK')}
        </button>
      }
    >
      <div className='guide'>
        <p>
          <img src='./icon.png' width={56} height={56} alt={brand.name} />
        </p>
        <p>{t('PWAGuide.Description')}</p>
        <p>{t('PWAGuide.PlayerButtons')}</p>
        <p>
          1. {t('PWAGuide.FirstStep')} <Icon name='share' />
        </p>
        <p>
          2. {t('PWAGuide.SecondStep.Select')} <b>{t('PWAGuide.SecondStep.AddToHomeScreen')}</b>
        </p>
      </div>
    </Dialog>
  )
}

import { useTranslation } from 'react-i18next'

import { brand } from '~/brand'
import { urls } from '~/lib/api'
import { useVersion } from '~/lib/torrents'
import { Icon } from '~/ui/Icon'

// Those who have worked on the program
const THANKS = [
  { name: '@Kigba', href: 'https://t.me/Kigba' },
  { name: '@wpresident', href: 'https://t.me/wpresident' },
]

const Links = ({ links }: { links: { name: string; href: string }[] }) => (
  <div className='row'>
    {links.map(({ name, href }) => (
      <a key={name} className='button' href={href} target='_blank' rel='noreferrer'>
        <Icon name='open' />
        {name}
      </a>
    ))}
  </div>
)

export const About = () => {
  const { t } = useTranslation()
  const version = useVersion()
  return (
    <section className='box stack'>
      <div className='row'>
        <img src='./icon.png' width={64} height={64} alt='' />
        <div>
          <h2>{brand.name}</h2>
          <small>{version}</small>
        </div>
      </div>
      <p>{t('ThanksToEveryone')}</p>
      <h3>{t('Links')}</h3>
      <Links
        links={[
          { name: t('ProjectSource'), href: brand.source },
          { name: t('Releases'), href: brand.releases },
          { name: t('NasReleases'), href: 'https://github.com/vladlenas' },
          { name: t('ApiDocs'), href: urls.apiDocs() },
        ]}
      />
      <h3>{t('SpecialThanks')}</h3>
      <Links links={THANKS} />
    </section>
  )
}

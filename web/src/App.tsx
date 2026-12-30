import { useEffect, useLayoutEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'

import { brand } from './brand'
import { AddDialog } from './features/add/AddDialog'
import { useDroppedFiles } from './features/add/useDroppedFiles'
import { InstallGuide } from './features/InstallGuide'
import { adding } from './features/library/actions'
import { DeleteQuestion } from './features/library/DeleteQuestion'
import { Library } from './features/library/Library'
import { PlayerHost } from './features/player/PlayerHost'
import { PlayHost } from './features/play/PlayHost'
import { Search } from './features/search/Search'
import { Server } from './features/server/Server'
import { SettingsPage } from './features/settings/SettingsPage'
import { TorrentPage } from './features/torrent/TorrentPage'
import { useLaunch } from './lib/launch'
import { useVersion } from './lib/torrents'
import { useViewedUpdates } from './lib/viewed'
import { Guard } from './ui/Guard'
import { Icon, type IconName } from './ui/Icon'
import { Mark } from './ui/Mark'
import { address, useRoute } from './ui/router'
import { useApplyTheme } from './ui/theme'
import { Toasts } from './ui/toast'

const Nav = ({ view }: { view: string }) => {
  const { t } = useTranslation()
  const version = useVersion()
  const link = (name: string, icon: IconName, text: string) => (
    <a
      className='nav-item'
      href={address(name)}
      aria-current={view === name || (view === 'torrent' && !name) ? 'page' : undefined}
    >
      <Icon name={icon} />
      {text}
    </a>
  )
  return (
    <nav className='nav' aria-label={brand.name}>
      <a className='nav-mark' href={address()} title={`${brand.name} ${version}`}>
        <Mark />
      </a>
      {link('', 'library', t('Library'))}
      {link('search', 'search', t('Search'))}
      <button type='button' className='nav-item' onClick={() => adding.set({})}>
        <Icon name='plus' />
        {t('Add')}
      </button>
      {link('server', 'server', t('Server'))}
      {link('settings', 'settings', t('SettingsDialog.Settings'))}
    </nav>
  )
}

const VIEWS: Record<string, (parts: string[]) => React.ReactNode> = {
  '': () => <Library />,
  torrent: ([hash = '', tab]) => <TorrentPage hash={hash} tab={tab} />,
  search: ([query]) => <Search query={query} />,
  server: ([part]) => <Server part={part} />,
  settings: ([section]) => <SettingsPage section={section} />,
}

// The place in the list stays when a torrent is opened from it.
const useScrollPlaces = (view: string) => {
  const places = useRef<Record<string, number>>({})
  useEffect(() => {
    window.history.scrollRestoration = 'manual'
    const note = () => {
      places.current[view] = window.scrollY
    }
    window.addEventListener('scroll', note, { passive: true })
    return () => window.removeEventListener('scroll', note)
  }, [view])
  useLayoutEffect(() => {
    window.scrollTo(0, (view === '' && places.current[view]) || 0)
  }, [view])
}

export const App = () => {
  const [name, ...parts] = useRoute()
  const view = name in VIEWS ? name : ''
  const [launch, forgetLaunch] = useLaunch()
  const wanted = adding.use()
  useApplyTheme()
  useViewedUpdates()
  useDroppedFiles()
  useScrollPlaces(view)

  useEffect(() => {
    if (!launch) return
    adding.set(launch)
    forgetLaunch()
  }, [launch, forgetLaunch])

  return (
    <>
      <div className='app'>
        <Nav view={view} />
        <main className='main'>
          <Guard place={[name, ...parts].join('/')}>{VIEWS[view](parts)}</Guard>
        </main>
      </div>
      {wanted && (
        <Guard isOver>
          <AddDialog
            // the system may open the next one while there is still one
            key={wanted.source || wanted.torrent?.hash || wanted.files?.map(file => file.name).join()}
            wanted={wanted}
            // a request may end when there is another one already
            onClose={() => adding.get() === wanted && adding.set(null)}
          />
        </Guard>
      )}
      <DeleteQuestion />
      <PlayHost />
      <Guard isOver>
        <PlayerHost />
      </Guard>
      <InstallGuide />
      <Toasts />
    </>
  )
}

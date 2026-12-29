import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { useGstRuntime } from '~/lib/gstreamer'
import { useStored } from '~/lib/stored'
import { Find, Spinner, Toggle } from '~/ui/parts'
import { address } from '~/ui/router'
import { changedLists } from './Access'
import { changed, DEFAULTS, useForm } from './form'
import { useSsl } from './Https'
import { SECTIONS, type Section } from './sections'
import { Setting } from './Setting'
import './settings.css'

export const SettingsPage = ({ section = '' }: { section?: string }) => {
  const { t } = useTranslation()
  const { isLoaded, save, hasChanges, ...form } = useForm()
  const [isPro, setIsPro] = useStored('isProMode', false)
  const [text, setText] = useState('')
  const [isSaving, setIsSaving] = useState(false)
  const hasGst = useGstRuntime().built_in
  const hasSsl = Boolean(useSsl()?.enabled)
  const hasLists = Object.keys(changedLists.use()).length > 0
  const isUnsaved = hasChanges || hasLists

  useEffect(() => {
    if (!isUnsaved) return undefined
    const ask = (event: BeforeUnloadEvent) => {
      event.preventDefault()
      // older browsers want this
      event.returnValue = ''
    }
    window.addEventListener('beforeunload', ask)
    return () => window.removeEventListener('beforeunload', ask)
  }, [isUnsaved])

  const possible = SECTIONS.filter(({ needs }) => !needs || { ssl: hasSsl, gstreamer: hasGst }[needs])
  const usual = possible.filter(({ isPro: isForPro }) => isPro || !isForPro)
  const open = usual.find(({ id }) => id === section) || usual[0]
  const wanted = text.trim().toLowerCase()
  const fits = (keys: (string | undefined)[]) => keys.some(key => key && t(key).toLowerCase().includes(wanted))
  // the search finds everything, whatever the mode is
  const shown: Section[] = wanted
    ? possible
        .map(part => ({
          ...part,
          items: part.items.filter(item => fits(item.kind === 'part' ? item.texts() : [item.label, item.hint])),
        }))
        .filter(({ items }) => items.length)
    : [open]

  return (
    <>
      <div className='page-head settings-head'>
        <h1>{t('SettingsDialog.Settings')}</h1>
        <Find label={t('Settings.Find')} value={text} onChange={setText} />
      </div>

      <div className='settings'>
        <nav className='settings-list' aria-label={t('SettingsDialog.Settings')}>
          {usual.map(({ id, name }) => (
            <a
              key={id}
              href={address('settings', id)}
              aria-current={!wanted && id === open.id ? 'page' : undefined}
              onClick={() => setText('')}
            >
              {t(name)}
            </a>
          ))}
        </nav>

        <div className='stack'>
          {!isLoaded && <Spinner />}
          {isLoaded &&
            shown.map(({ id, name, items }) => (
              <section key={id} className='box settings-box' aria-label={t(name)}>
                <h2>{t(name)}</h2>
                {items.map(item =>
                  item.kind === 'part' ? (
                    <div key={item.name}>{item.view(form)}</div>
                  ) : (
                    (isPro || !item.isPro || wanted) && (
                      <Setting key={item.name} item={item} form={form} isPro={isPro} />
                    )
                  ),
                )}
              </section>
            ))}
          {wanted && !shown.length && <p className='soft'>{t('NothingFound')}</p>}

          {isLoaded && !wanted && (
            <section className='box settings-box'>
              <Toggle
                label={t('SettingsDialog.ProMode')}
                hint={t('Settings.ProHint')}
                isOn={isPro}
                onChange={setIsPro}
              />
              <button type='button' className='button' onClick={() => form.change(DEFAULTS)}>
                {t('SettingsDialog.ResetToDefault')}
              </button>
            </section>
          )}
        </div>
      </div>

      {hasChanges && (
        <div className='settings-save' role='status'>
          <span>{t('Settings.Unsaved')}</span>
          <button type='button' className='button' onClick={() => changed.set({})}>
            {t('Cancel')}
          </button>
          <button
            type='button'
            className='button button-main'
            disabled={isSaving}
            onClick={async () => {
              setIsSaving(true)
              await save()
              setIsSaving(false)
            }}
          >
            {t('Save')}
          </button>
        </div>
      )}
    </>
  )
}

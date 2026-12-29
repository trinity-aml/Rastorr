import { useState } from 'react'
import { useTranslation } from 'react-i18next'

import { post, urls } from '~/lib/api'
import { libraryAsJson, libraryAsMagnets, libraryAsTorrs, parseLibrary, saveText } from '~/lib/library'
import { readText } from '~/lib/readFile'
import { useTorrents } from '~/lib/torrents'
import type { Torrent } from '~/lib/types'
import { Question } from '~/ui/Dialog'
import { Icon } from '~/ui/Icon'
import { FileButton } from '~/ui/parts'
import { toast } from '~/ui/toast'

const FORMATS: { label: string; name: string; type: string; write: (torrents: Torrent[]) => string }[] = [
  { label: 'ExportJson', name: 'torrserver-library.json', type: 'application/json', write: libraryAsJson },
  { label: 'ExportMagnets', name: 'torrserver-magnets.txt', type: 'text/plain', write: libraryAsMagnets },
  { label: 'ExportTorrs', name: 'torrserver-torrs.txt', type: 'text/plain', write: libraryAsTorrs },
]

const Export = ({ torrents }: { torrents: Torrent[] }) => {
  const { t } = useTranslation()
  return (
    <section className='box stack'>
      <div>
        <h2>{t('ExportLibrary')}</h2>
        <small>{t('ExportLibraryCount', { count: torrents.length })}</small>
      </div>
      {FORMATS.map(({ label, name, type, write }) => (
        <button
          key={name}
          type='button'
          className='button'
          disabled={!torrents.length}
          onClick={() => saveText(name, write(torrents), type)}
        >
          <Icon name='download' />
          {t(label)}
        </button>
      ))}
    </section>
  )
}

const Import = () => {
  const { t } = useTranslation()
  const [text, setText] = useState('')
  const [chosen, setChosen] = useState<File>()
  const [progress, setProgress] = useState<{ ok: number; fail: number; total: number }>()
  const [isBusy, setIsBusy] = useState(false)

  const run = async () => {
    const entries = parseLibrary(text)
    const count = { ok: 0, fail: 0, total: entries.length }
    setProgress(count)
    setIsBusy(true)
    // one after another, a large library would be too much for the server at once
    for (const { link, title, category, poster } of entries) {
      try {
        await post(urls.torrents(), { action: 'add', link, title, category, poster, save_to_db: true })
        count.ok += 1
      } catch {
        count.fail += 1
      }
      setProgress({ ...count })
    }
    setIsBusy(false)
  }

  return (
    <section className='box stack'>
      <div>
        <h2>{t('ImportLibrary')}</h2>
        <small>{t('ImportLibraryHint')}</small>
      </div>
      <div className='row'>
        <FileButton
          label={t('OpenFile')}
          accept='.txt,.json,application/json,text/plain'
          file={chosen}
          onChange={async file => {
            setChosen(file)
            if (file) setText(await readText(file))
          }}
        />
      </div>
      <textarea
        className='input'
        aria-label={t('Links')}
        placeholder={t('ImportLibraryPlaceholder')}
        value={text}
        onChange={event => setText(event.target.value)}
      />
      {progress && (
        <p role='status'>
          {isBusy && progress.total > 0 && <progress value={progress.ok + progress.fail} max={progress.total} />}{' '}
          {t('ImportLibraryResult', progress)}
        </p>
      )}
      <button type='button' className='button button-main' disabled={isBusy || !text.trim()} onClick={() => void run()}>
        {t(isBusy ? 'ImportLibraryImporting' : 'Import')}
      </button>
    </section>
  )
}

const RemoveAll = () => {
  const { t } = useTranslation()
  const [isAsked, setIsAsked] = useState(false)
  return (
    <section className='box stack'>
      <h2>{t('RemoveAll')}</h2>
      <button type='button' className='button' onClick={() => setIsAsked(true)}>
        <Icon name='trash' />
        {t('RemoveAll')}
      </button>
      {isAsked && (
        <Question
          title={t('DeleteTorrents?')}
          action={t('RemoveAll')}
          wait={5}
          onClose={() => setIsAsked(false)}
          onYes={() => void post(urls.torrents(), { action: 'wipe' }).catch(() => toast(t('ActionFailed')))}
        />
      )}
    </section>
  )
}

export const LibraryFiles = () => {
  const { torrents = [] } = useTorrents()
  return (
    <div className='duo'>
      <Import />
      <div className='stack'>
        <Export torrents={torrents} />
        {torrents.length > 0 && <RemoveAll />}
      </div>
    </div>
  )
}

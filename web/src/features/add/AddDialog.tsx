import { useQueries, useQuery } from '@tanstack/react-query'
import { useCallback, useId, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'

import { post, urls } from '~/lib/api'
import { parseTitle } from '~/lib/titles'
import { hashOfSource, isTorrentSource, nameOfSource, readTorrentFile, titleOf } from '~/lib/torrentSource'
import { useTorrents } from '~/lib/torrents'
import { adding, type Adding, type Editing } from '~/features/library/actions'
import { Dialog } from '~/ui/Dialog'
import { Icon } from '~/ui/Icon'
import { Round, Toggle } from '~/ui/parts'
import { go } from '~/ui/router'
import { toast } from '~/ui/toast'
import { EMPTY, Fields, type Draft } from './Fields'
import './add.css'

interface FormProps {
  title: string
  action: string
  canSave: boolean
  // tells whether it has worked: then the dialog is closed
  onSave: () => Promise<boolean>
  onClose: () => void
  children: ReactNode
}

const Form = ({ title, action, canSave, onSave, onClose, children }: FormProps) => {
  const { t } = useTranslation()
  const id = useId()
  const [isSaving, setIsSaving] = useState(false)
  const save = async (event: FormEvent) => {
    event.preventDefault()
    if (!canSave || isSaving) return
    setIsSaving(true)
    const isDone = await onSave()
    setIsSaving(false)
    if (isDone) onClose()
  }
  return (
    <Dialog
      title={title}
      onClose={onClose}
      width='wide'
      actions={
        <>
          <button type='button' className='button' onClick={onClose}>
            {t('Cancel')}
          </button>
          <button type='submit' form={id} className='button button-main' disabled={!canSave || isSaving}>
            {action}
          </button>
        </>
      }
    >
      <form id={id} className='add' onSubmit={save}>
        {children}
      </form>
    </Dialog>
  )
}

const KeepSwitch = ({ isKept, onChange }: { isKept: boolean; onChange: (isKept: boolean) => void }) => {
  const { t } = useTranslation()
  return (
    <Toggle
      label={t('AddDialog.SaveToLibrary')}
      hint={!isKept && t('AddDialog.SaveToLibraryHint')}
      isOn={isKept}
      onChange={onChange}
    />
  )
}

const ChooseFiles = () => {
  const { t } = useTranslation()
  return (
    <label className='add-files'>
      <input
        type='file'
        className='hidden-text'
        multiple
        accept='.torrent,application/x-bittorrent'
        onChange={event => {
          const files = [...(event.target.files || [])]
          if (files.length) adding.set({ files })
        }}
      />
      <Icon name='upload' />
      <span>{t('ChooseTorrentFiles')}</span>
    </label>
  )
}

const AddSource = ({ wanted = '', onClose }: { wanted?: string; onClose: () => void }) => {
  const { t } = useTranslation()
  const { torrents } = useTorrents()
  const [text, setText] = useState(wanted)
  const [draft, setDraft] = useState(EMPTY)
  const [isKept, setIsKept] = useState(true)
  const change = useCallback((changes: Partial<Draft>) => setDraft(known => ({ ...known, ...changes })), [])

  const source = text.trim()
  const isRight = isTorrentSource(source)
  const hash = hashOfSource(source)
  const known = hash ? torrents?.find(torrent => torrent.hash === hash) : undefined
  const described = useQuery({
    queryKey: ['source', source],
    queryFn: ({ signal }) => nameOfSource(source, signal),
    enabled: isRight,
    staleTime: Infinity,
  }).data

  const save = async () => {
    try {
      await post(urls.torrents(), { action: 'add', link: source, ...draft, save_to_db: isKept })
      toast(t('Torznab.TorrentAddedSuccessfully'))
      return true
    } catch (error) {
      toast((error as Error).message || t('Torznab.FailedToAddTorrent'))
      return false
    }
  }

  return (
    <Form title={t('AddNewTorrent')} action={t('Add')} canSave={isRight && !known} onSave={save} onClose={onClose}>
      <label className='field'>
        <span>{t('AddDialog.TorrentSourceLink')}</span>
        <input
          className='input'
          data-first
          autoComplete='off'
          value={text}
          placeholder={t('AddDialog.TorrentSourceOptions')}
          onChange={event => {
            setText(event.target.value)
            setDraft(EMPTY)
          }}
        />
      </label>
      {source && !isRight && (
        <p className='note note-bad' role='status'>
          {t('AddDialog.WrongTorrentSource')}
        </p>
      )}
      {known && (
        <div className='note row' role='status'>
          <span className='grow'>{t('AddDialog.HashExists')}</span>
          <button
            type='button'
            className='button button-small'
            onClick={() => {
              onClose()
              go('torrent', known.hash)
            }}
          >
            {t('Details')}
          </button>
        </div>
      )}
      {!source && <ChooseFiles />}
      {isRight && !known && (
        <>
          <Fields
            key={source}
            draft={draft}
            name={described?.name || ''}
            guess={described?.name ? titleOf(described) : ''}
            onChange={change}
          />
          <KeepSwitch isKept={isKept} onChange={setIsKept} />
        </>
      )}
    </Form>
  )
}

const usualTitle = (file: File) => file.name.replace(/\.torrent$/i, '')

interface FileProps {
  number: number
  file: File
  draft: Draft
  name: string
  guess: string
  onChange: (number: number, changes: Partial<Draft>) => void
  onRemove?: () => void
}

const FileFields = ({ number, file, draft, name, guess, onChange, onRemove }: FileProps) => {
  const { t } = useTranslation()
  const change = useCallback((changes: Partial<Draft>) => onChange(number, changes), [number, onChange])
  return (
    <section className='add-file' aria-label={file.name}>
      <Fields draft={draft} name={name} guess={guess} given={usualTitle(file)} onChange={change} />
      {onRemove && <Round icon='close' label={`${file.name}: ${t('RemoveFromList')}`} onClick={onRemove} />}
    </section>
  )
}

const AddFiles = ({ files, onClose }: { files: File[]; onClose: () => void }) => {
  const { t } = useTranslation()
  const { torrents } = useTorrents()
  const [drafts, setDrafts] = useState(() => files.map(file => ({ ...EMPTY, title: usualTitle(file) })))
  const [removed, setRemoved] = useState<number[]>([])
  const [isKept, setIsKept] = useState(true)
  const change = useCallback(
    (number: number, changes: Partial<Draft>) =>
      setDrafts(known => known.map((draft, index) => (index === number ? { ...draft, ...changes } : draft))),
    [],
  )

  const described = useQueries({
    queries: files.map(file => ({
      queryKey: ['file', file.name, file.size, file.lastModified],
      queryFn: () => readTorrentFile(file),
      staleTime: Infinity,
      retry: false,
    })),
  })
  const isKnown = (number: number) => {
    const hash = described[number].data?.hash
    return Boolean(hash && torrents?.some(torrent => torrent.hash === hash))
  }
  const wanted = files.map((_, number) => number).filter(number => !removed.includes(number))
  const fresh = wanted.filter(number => !isKnown(number))

  const save = async () => {
    const answers = await Promise.allSettled(
      fresh.map(number => {
        const { title, poster, category } = drafts[number]
        const form = new FormData()
        // any value would mean yes
        if (isKept) form.append('save', 'true')
        form.append('file', files[number])
        // without one it is called what the torrent says
        if (title) form.append('title', title)
        if (poster) form.append('poster', poster)
        if (category) form.append('category', category)
        return post(urls.upload(), form)
      }),
    )
    const fail = answers.filter(({ status }) => status === 'rejected').length
    toast(
      fail
        ? t('ImportLibraryResult', { ok: fresh.length - fail, fail, total: fresh.length })
        : t('Torznab.TorrentAddedSuccessfully'),
    )
    return fail < fresh.length
  }

  return (
    <Form
      title={t('AddNewTorrent')}
      action={fresh.length > 1 ? `${t('Add')} (${fresh.length})` : t('Add')}
      canSave={fresh.length > 0}
      onSave={save}
      onClose={onClose}
    >
      {fresh.length < wanted.length && (
        <p className='note' role='status'>
          {wanted.length === 1
            ? t('AddDialog.HashExists')
            : t('AlreadyThere', { number: wanted.length - fresh.length })}
        </p>
      )}
      {fresh.map(number => (
        <FileFields
          key={number}
          number={number}
          file={files[number]}
          draft={drafts[number]}
          name={described[number].data?.name || ''}
          guess={described[number].data ? titleOf(described[number].data) : ''}
          onChange={change}
          onRemove={fresh.length > 1 ? () => setRemoved([...removed, number]) : undefined}
        />
      ))}
      {fresh.length > 0 && <KeepSwitch isKept={isKept} onChange={setIsKept} />}
    </Form>
  )
}

const Edit = ({ torrent, onClose }: { torrent: Editing; onClose: () => void }) => {
  const { t } = useTranslation()
  const { hash, title, name = '', poster = '', category = '' } = torrent
  const [draft, setDraft] = useState<Draft>({ title, poster, category })
  const change = useCallback((changes: Partial<Draft>) => setDraft(known => ({ ...known, ...changes })), [])

  const save = async () => {
    try {
      await post(urls.torrents(), { action: 'set', hash, ...draft, title: draft.title || name })
      return true
    } catch {
      toast(t('ActionFailed'))
      return false
    }
  }

  return (
    <Form title={t('EditTorrent')} action={t('Save')} canSave onSave={save} onClose={onClose}>
      <Fields
        draft={draft}
        name={name}
        guess={parseTitle(name || title).title}
        isPosterChosen={Boolean(poster)}
        onChange={change}
      />
    </Form>
  )
}

export const AddDialog = ({ wanted, onClose }: { wanted: Adding; onClose: () => void }) => {
  if (wanted.torrent) return <Edit torrent={wanted.torrent} onClose={onClose} />
  if (wanted.files) return <AddFiles files={wanted.files} onClose={onClose} />
  return <AddSource wanted={wanted.source} onClose={onClose} />
}

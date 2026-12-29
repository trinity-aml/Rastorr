import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { CATEGORIES, categoryName } from '~/lib/categories'
import { Poster } from '~/features/library/Poster'
import { Round } from '~/ui/parts'
import { usePosters } from './usePosters'

export interface Draft {
  title: string
  poster: string
  category: string
}

export const EMPTY: Draft = { title: '', poster: '', category: '' }

interface Props {
  draft: Draft
  // what the torrent says itself
  name: string
  // what the film may be called
  guess: string
  // a title that was filled in, not written by the user: posters are found by the guess
  given?: string
  // the poster is that of the user, not the first one that is found
  isPosterChosen?: boolean
  // must stay the same function
  onChange: (changes: Partial<Draft>) => void
}

// Title, poster and category of a torrent
export const Fields = ({ draft, name, guess, given, isPosterChosen = false, onChange }: Props) => {
  const { t, i18n } = useTranslation()
  const [isChosen, setIsChosen] = useState(isPosterChosen)
  const written = draft.title === given ? '' : draft.title
  const { isPossible, found, isFetching, refetch, language, setLanguage } = usePosters(written || guess)
  const choose = (poster: string) => {
    setIsChosen(true)
    onChange({ poster })
  }

  useEffect(() => {
    if (!isChosen && found) onChange({ poster: found[0] || '' })
  }, [isChosen, found, onChange])

  const isUnknown = draft.category && !CATEGORIES.some(({ id }) => id === draft.category)
  return (
    <div className='fields'>
      <div className='fields-poster'>
        <Poster src={draft.poster} title={draft.title || name} />
      </div>
      <div className='fields-in'>
        {name && (
          <p className='fields-name'>
            <small>{t('AddDialog.OriginalTorrentTitle')}</small>
            {name}
          </p>
        )}
        <label className='field'>
          <span>{t('AddDialog.TitleBlank')}</span>
          <input
            className='input'
            value={draft.title}
            placeholder={name}
            onChange={event => onChange({ title: event.target.value })}
          />
          <small>{t('AddDialog.TitleBlankHelperText')}</small>
        </label>
        <label className='field'>
          <span>{t('AddDialog.CategoryHelperText')}</span>
          <select
            className='input'
            value={draft.category}
            onChange={event => onChange({ category: event.target.value })}
          >
            <option value=''>{t('Uncategorized')}</option>
            {isUnknown && <option value={draft.category}>{categoryName(draft.category, t)}</option>}
            {CATEGORIES.map(({ id }) => (
              <option key={id} value={id}>
                {categoryName(id, t)}
              </option>
            ))}
          </select>
        </label>
        <label className='field'>
          <span>{t('AddDialog.AddPosterLinkInput')}</span>
          <input
            className='input'
            type='url'
            value={draft.poster}
            onChange={event => {
              // without one the first that is found comes back
              setIsChosen(Boolean(event.target.value))
              onChange({ poster: event.target.value })
            }}
          />
        </label>
        <div className='row'>
          {draft.poster && (
            <button type='button' className='button button-small' onClick={() => choose('')}>
              {t('NoPoster')}
            </button>
          )}
          {isPossible && i18n.language !== 'en' && (
            <button
              type='button'
              className='button button-small'
              aria-label={`${t('PosterLanguage')}: ${language.toUpperCase()}`}
              onClick={() => {
                setLanguage(language === 'en' ? 'ru' : 'en')
                setIsChosen(false)
              }}
            >
              {t('PosterLanguage')}: {language.toUpperCase()}
            </button>
          )}
          {isPossible && (
            <Round icon='drop' label={t('FindPosters')} isDisabled={isFetching} onClick={() => void refetch()} />
          )}
        </div>
      </div>
      {found && found.length > 1 && (
        <div className='fields-posters' role='group' aria-label={t('Posters')}>
          {found.map((poster, index) => (
            <button
              key={poster}
              type='button'
              aria-label={`${t('Poster')} ${index + 1}`}
              aria-pressed={poster === draft.poster}
              onClick={() => choose(poster)}
            >
              <img src={poster} alt='' loading='lazy' />
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

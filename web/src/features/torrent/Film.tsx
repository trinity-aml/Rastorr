import { useQuery } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { POSTERS } from '~/features/add/usePosters'
import { findFilm, wantedFilm, type Film, type Person } from '~/lib/film'
import { countryName, formatDate, formatRating, languageName } from '~/lib/format'
import type { Torrent } from '~/lib/types'
import { Icon } from '~/ui/Icon'
import { useWidth } from '~/ui/useWidth'
import './film.css'

// What TMDB knows about the film, undefined if nothing
export const useFilm = (torrent: Torrent) => {
  const { i18n } = useTranslation()
  const wanted = wantedFilm(torrent)
  return (
    useQuery({
      queryKey: [...POSTERS, 'film', i18n.language, wanted],
      queryFn: ({ signal }) => findFilm(wanted!, i18n.language, signal),
      enabled: Boolean(wanted),
      staleTime: Infinity,
      gcTime: 30 * 60_000,
      retry: false,
    }).data || undefined
  )
}

// A picture that fills what it is in, and is not there if it cannot be loaded
export const Backdrop = ({ src }: { src: string }) => {
  const [isShown, setIsShown] = useState(true)
  return isShown ? (
    <div className='film-back'>
      <img src={src} alt='' onError={() => setIsShown(false)} />
    </div>
  ) : null
}

const useLength = () => {
  const { t } = useTranslation()
  return (minutes: number) =>
    minutes < 60
      ? t('MinutesLong', { minutes })
      : [
          t('HoursLong', { hours: Math.floor(minutes / 60) }),
          minutes % 60 && t('MinutesLong', { minutes: minutes % 60 }),
        ]
          .filter(Boolean)
          .join(' ')
}

const Overview = ({ text }: { text: string }) => {
  const { t } = useTranslation()
  const [isWhole, setIsWhole] = useState(false)
  const [isCut, setIsCut] = useState(false)
  const [box, width] = useWidth<HTMLDivElement>()
  const paragraph = useRef<HTMLParagraphElement>(null)
  useEffect(() => {
    const { scrollHeight = 0, clientHeight = 0 } = paragraph.current || {}
    if (!isWhole) setIsCut(scrollHeight > clientHeight + 1)
  }, [width, text, isWhole])

  return (
    <div ref={box}>
      <p ref={paragraph} className={isWhole ? '' : 'film-cut'}>
        {text}
      </p>
      {isCut && (
        <button type='button' className='film-more' aria-expanded={isWhole} onClick={() => setIsWhole(!isWhole)}>
          {t(isWhole ? 'ShowLess' : 'ShowMore')}
        </button>
      )}
    </div>
  )
}

// Below the title: what kind of film it is, what it is about, and who has made it
export const FilmHead = ({ film }: { film: Film }) => {
  const { t } = useTranslation()
  const length = useLength()
  const { rating, genres, years, minutes, age, seasons, isSeries, overview, directors, cast } = film
  const facts = [
    genres.slice(0, 3).join(', '),
    years,
    isSeries && seasons > 0 && t('SeasonsCount', { number: seasons }),
    minutes > 0 && length(minutes),
  ].filter(Boolean)
  const stars = cast.slice(0, 3).map(({ name }) => name)

  return (
    <div className='film-head'>
      <p className='film-facts'>
        {rating > 0 && <b title={t('Rating')}>★ {formatRating(rating)}</b>}
        <span className='film-kind'>{facts.join(' · ')}</span>
        {age && <span className='film-age'>{age}</span>}
      </p>
      {overview && <Overview text={overview} />}
      <dl className='film-makers'>
        {directors.length > 0 && (
          <div>
            <dt>{t(isSeries ? 'CreatedBy' : 'DirectedBy')}</dt>
            <dd>{directors.slice(0, 3).join(', ')}</dd>
          </div>
        )}
        {stars.length > 0 && (
          <div>
            <dt>{t('Starring')}</dt>
            <dd>{stars.join(', ')}</dd>
          </div>
        )}
      </dl>
    </div>
  )
}

const Photo = ({ name, photo }: Person) => {
  const [isShown, setIsShown] = useState(Boolean(photo))
  const initials = name
    .split(/\s+/)
    .map(word => word[0])
    .filter((_, index, all) => index === 0 || index === all.length - 1)
    .join('')
  return (
    <span className='person-photo' aria-hidden='true'>
      {isShown ? <img src={photo} alt='' loading='lazy' onError={() => setIsShown(false)} /> : initials}
    </span>
  )
}

// Below the files: the actors, and all that is known
export const FilmMore = ({ film }: { film: Film }) => {
  const { t } = useTranslation()
  const { id, isSeries, title, original, date, countries, studios, directors, writers, language, seasons, episodes } =
    film
  const facts: [name: string, value: string][] = [
    [t('Title'), title],
    [t('OriginalTitle'), original === title ? '' : original],
    [t('Premiere'), date && formatDate(date)],
    [t('Countries'), countries.map(countryName).join(', ')],
    [t('OriginalLanguage'), language && languageName(language)],
    [t(isSeries ? 'CreatedBy' : 'DirectedBy'), directors.join(', ')],
    [t('WrittenBy'), writers.join(', ')],
    [t(isSeries ? 'Channel' : 'Studio'), studios.join(', ')],
    [t('Episodes'), isSeries && episodes ? `${episodes} · ${t('SeasonsCount', { number: seasons })}` : ''],
  ]

  return (
    <>
      {film.cast.length > 0 && (
        <section className='film-part' aria-label={t('Actors')}>
          <h2>{t('Actors')}</h2>
          {/* the keyboard can scroll it */}
          <ul className='people' tabIndex={0}>
            {film.cast.map(person => (
              <li key={`${person.name} ${person.role}`}>
                <Photo {...person} />
                <b>{person.name}</b>
                <span className='soft'>{person.role}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section className='film-part box' aria-label={t(isSeries ? 'AboutSeries' : 'AboutFilm')}>
        <h2>{t(isSeries ? 'AboutSeries' : 'AboutFilm')}</h2>
        <dl className='film-table'>
          {facts
            .filter(([, value]) => value)
            .map(([name, value]) => (
              <div key={name}>
                <dt>{name}</dt>
                <dd>{value}</dd>
              </div>
            ))}
        </dl>
        <div className='row'>
          <a
            className='button button-small'
            href={`https://www.themoviedb.org/${isSeries ? 'tv' : 'movie'}/${id}`}
            target='_blank'
            rel='noreferrer'
          >
            <Icon name='open' />
            TMDB
          </a>
          {/^tt\d+$/.test(film.imdb) && (
            <a
              className='button button-small'
              href={`https://www.imdb.com/title/${film.imdb}/`}
              target='_blank'
              rel='noreferrer'
            >
              <Icon name='open' />
              IMDb
            </a>
          )}
        </div>
        <small>{t('TmdbNotice')}</small>
      </section>
    </>
  )
}

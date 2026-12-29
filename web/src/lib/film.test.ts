import { chooseFilm, describeFilm, wantedFilm, type Found } from './film'
import { FILM, SERIES } from '~/test/tools'

const wanted = (title: string, more = {}) => wantedFilm({ ...FILM, category: '', data: '', name: '', title, ...more })!
const movie = (id: number, title: string, year: number, original = title): Found => ({
  id,
  media_type: 'movie',
  title,
  original_title: original,
  release_date: `${year}-02-06`,
})
const series = (id: number, name: string, year: number, original = name): Found => ({
  id,
  media_type: 'tv',
  name,
  original_name: original,
  first_air_date: `${year}-02-06`,
})

test('the names, the year and the kind are read from what trackers write', () => {
  expect(wanted('Метрополис / Metropolis (1927) BDRip 1080p')).toMatchObject({
    names: ['Метрополис', 'Metropolis'],
    year: 1927,
    isSeries: false,
  })
  expect(wanted('Metropolis', { name: 'Metropolis.1927.1080p.BDRip.mkv' })).toMatchObject({
    names: ['Metropolis'],
    year: 1927,
  })
  const show = wanted('Пионер Один / Pioneer One / Сезон: 1 / Серии: 1-6 из 6 (Bracey Smith) [2010, США, WEB-DL]')
  expect(show).toMatchObject({ names: ['Пионер Один', 'Pioneer One'], year: 2010, isSeries: true })
  const dune = wanted('Дюна: Часть вторая / Dune: Part Two (Дени Вильнёв / Denis Villeneuve) [2024, США, WEB-DL 2160p]')
  expect(dune).toMatchObject({ names: ['Дюна: Часть вторая', 'Dune: Part Two'], year: 2024, isSeries: false })
  const bad = wanted('[Netflix] Во все тяжкие (Сезон 1-5) / Breaking Bad')
  expect(bad).toMatchObject({ names: ['Во все тяжкие', 'Breaking Bad'], isSeries: true })
  // names that are years
  expect(wanted('2012 (2009) BDRip')).toMatchObject({ names: ['2012'], year: 2009 })
  expect(wanted('1917 (2019) BDRip')).toMatchObject({ names: ['1917'], year: 2019 })
  // a word is not a number of a season
  expect(wanted('Season of the Witch (2011) BDRip').names).toEqual(['Season of the Witch'])
  expect(wantedFilm(SERIES)).toMatchObject({ names: ['Pioneer One'], isSeries: true })
})

test('nothing is asked about music', () => {
  expect(wantedFilm({ ...FILM, category: 'music' })).toBeNull()
  const files = [1, 2].map(id => ({ id, path: `Bach/${id}.flac`, length: 1 }))
  expect(wantedFilm({ ...FILM, category: '', file_stats: files })).toBeNull()
})

test('of films with one name it is the one of the year', () => {
  const found = [movie(1, 'Метрополис', 2001, 'メトロポリス'), movie(2, 'Метрополис', 1927, 'Metropolis')]
  expect(chooseFilm(found, wanted('Метрополис (1927)'))?.id).toBe(2)
  // years of trackers are one off at times
  expect(chooseFilm(found, wanted('Metropolis 1926'))?.id).toBe(2)
  expect(chooseFilm(found, wanted('Metropolis 1950'))).toBeUndefined()
  expect(chooseFilm(found, wanted('Метрополис'))?.id).toBe(1)
})

test('names are the same with other dots, accents and letters', () => {
  const found = [movie(1, 'Носферату: Симфония ужаса', 1922, 'Nosferatu, eine Symphonie des Grauens')]
  expect(chooseFilm(found, wanted('Носферату. Симфония ужаса (1922)'))?.id).toBe(1)
  expect(chooseFilm([movie(1, 'Amélie', 2001)], wanted('Amelie'))?.id).toBe(1)
  expect(chooseFilm([movie(1, 'Матрица', 1999, 'The Matrix')], wanted('Matrix.1999.1080p'))?.id).toBe(1)
  expect(chooseFilm([movie(1, 'Ёлки', 2010)], wanted('Елки (2010)'))?.id).toBe(1)
})

test('another name is enough only for the first one of the same year', () => {
  const found = [movie(1, 'Something else', 1927), movie(2, 'Not this', 1927)]
  expect(chooseFilm(found, wanted('Working title (1927)'))?.id).toBe(1)
  expect(chooseFilm(found, wanted('Working title (1930)'))).toBeUndefined()
  expect(chooseFilm(found, wanted('Working title'))).toBeUndefined()
})

test('a series is no film, and its later seasons have later years', () => {
  const found = [movie(1, 'Pioneer One', 2012), series(2, 'Pioneer One', 2010)]
  expect(chooseFilm(found, wanted('Pioneer One S02 2012'))?.id).toBe(2)
  expect(chooseFilm(found, wanted('Pioneer One', { category: 'tv' }))?.id).toBe(2)
  expect(chooseFilm(found, wanted('Pioneer One', { category: 'movie' }))?.id).toBe(1)
  expect(chooseFilm([series(2, 'Pioneer One', 2010)], wanted('Pioneer One S01 2005'))).toBeUndefined()
  expect(chooseFilm([{ id: 3, media_type: 'person', name: 'Pioneer One' }], wanted('Pioneer One'))).toBeUndefined()
})

test('the poster that was chosen says it best', () => {
  const found = [movie(1, 'Metropolis', 1927), { ...movie(2, 'Metropolis', 2001), poster_path: '/abc.jpg' }]
  const poster = 'https://image.tmdb.org/t/p/w300/abc.jpg'
  expect(chooseFilm(found, wanted('Metropolis (1927)', { poster }))?.id).toBe(2)
})

test('what TMDB says is told in few words, also if much is missing', () => {
  const crew = [
    { name: 'Fritz Lang', job: 'Director' },
    { name: 'Thea von Harbou', job: 'Screenplay' },
    { name: 'Thea von Harbou', job: 'Story' },
  ]
  const film = describeFilm(
    {
      id: 1,
      title: 'Metropolis',
      release_date: '1927-02-06',
      vote_average: 8.1,
      vote_count: 3,
      backdrop_path: '/b.jpg',
      credits: { cast: [{ name: 'Brigitte Helm', character: 'Maria', profile_path: null }], crew },
      release_dates: {
        results: [
          { iso_3166_1: 'US', release_dates: [{ certification: 'NR' }] },
          { iso_3166_1: 'RU', release_dates: [{ certification: '' }, { certification: '12+' }] },
        ],
      },
    },
    false,
    'RU',
    'https://pictures',
  )
  expect(film).toMatchObject({
    years: '1927',
    age: '12+',
    // three votes say nothing
    rating: 0,
    backdrop: 'https://pictures/t/p/w1280/b.jpg',
    directors: ['Fritz Lang'],
    writers: ['Thea von Harbou'],
    cast: [{ name: 'Brigitte Helm', role: 'Maria', photo: '' }],
  })
  const goesOn = { id: 2, name: 'Show', first_air_date: '2020-01-01', last_air_date: '2024-01-01', in_production: true }
  expect(describeFilm(goesOn, true, 'RU', '')).toMatchObject({ title: 'Show', years: '2020 –', age: '', cast: [] })
  expect(describeFilm({ ...goesOn, in_production: false }, true, 'RU', '').years).toBe('2020 – 2024')
})

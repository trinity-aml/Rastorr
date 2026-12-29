import { noteWatched, readWatchHistory } from './watchHistory'

beforeEach(() => localStorage.clear())

test('the last file of each torrent is known, with the sound that was chosen', () => {
  noteWatched('ab', 1, 2)
  noteWatched('ab', 3)
  noteWatched('cd', 1)
  expect(readWatchHistory()).toMatchObject({ ab: { file: 3, audio: 2 }, cd: { file: 1 } })
})

test('it does not grow for ever, and rubbish does no harm', () => {
  localStorage.setItem('watchHistory', '{')
  expect(readWatchHistory()).toEqual({})
  let now = 0
  jest.spyOn(Date, 'now').mockImplementation(() => {
    now += 1
    return now
  })
  Array.from({ length: 205 }, (_, index) => noteWatched(`t${index}`, 1))
  expect(Object.keys(readWatchHistory())).toHaveLength(200)
  expect(readWatchHistory().t4).toBeUndefined()
  expect(readWatchHistory().t5).toBeDefined()
  jest.restoreAllMocks()
})

import { act, screen, waitFor } from '@testing-library/react'

import { rememberBitRates, useBitRate } from './bitRate'
import type { ViewedFile } from './types'
import { removeViewed, setViewed, useViewed, useViewedUpdates } from './viewed'
import { mockServer, show } from '~/test/tools'

const List = () => {
  useViewedUpdates()
  return <p>{useViewed().map(({ hash, file_index: file, timecode }) => `${hash}:${file}:${timecode} `)}</p>
}

test('the list follows changes that are made here and by others', async () => {
  let onServer: ViewedFile[] | null = [{ hash: 'ab', file_index: 1, timecode: 5 }]
  const requests = mockServer({ '/viewed': () => onServer })
  show(<List />)
  await screen.findByText('ab:1:5')

  onServer = [{ hash: 'ab', file_index: 1, timecode: 7 }]
  await act(() => setViewed('ab', 1, 7.9))
  await screen.findByText('ab:1:7')
  expect(requests.map(({ body }) => body)).toEqual([
    { action: 'list' },
    { action: 'set', hash: 'ab', file_index: 1, timecode: 7 },
    { action: 'list' },
  ])

  onServer = null
  await act(() => removeViewed('ab', 1))
  await waitFor(() => expect(screen.queryByText(/ab/)).toBeNull())

  onServer = [{ hash: 'ab', file_index: 2, timecode: 0 }]
  act(() => void window.dispatchEvent(new Event('visibilitychange')))
  await screen.findByText('ab:2:0')
})

test('what is changed before the first list has come is not lost', async () => {
  let onServer: ViewedFile[] = []
  const answers: (() => void)[] = []
  mockServer({
    '/viewed': ({ action }: { action?: string }) => {
      if (action !== 'list') return {}
      const list = onServer
      return new Promise(resolve => answers.push(() => resolve(list)))
    },
  })
  show(<List />)
  await waitFor(() => expect(answers).toHaveLength(1))
  onServer = [{ hash: 'ab', file_index: 1, timecode: 0 }]
  await act(() => setViewed('ab', 1))
  await waitFor(() => expect(answers).toHaveLength(2))
  answers.forEach(answer => answer())
  await screen.findByText('ab:1:0')
})

const Rate = ({ hash, file, isWatched = true }: { hash: string; file?: number; isWatched?: boolean }) => (
  <p>{useBitRate(hash, file, isWatched)}</p>
)

test('the bit rate is remembered from the preload, or asked for once', async () => {
  const requests = mockServer({ '/ffp/b/7': { format: { bit_rate: '5000' } } })
  const torrent = { title: '', stat: 3 }
  rememberBitRates([
    { ...torrent, hash: 'a', bit_rate: '4000' },
    { ...torrent, hash: 'b' },
  ])
  // the preload is over
  rememberBitRates([
    { ...torrent, hash: 'a' },
    { ...torrent, hash: 'b' },
  ])

  const { rerender } = show(<Rate hash='a' file={1} />)
  await screen.findByText('4000')
  rerender(<Rate hash='b' />)
  await screen.findByText('0')
  // to ask would start the torrent
  rerender(<Rate hash='b' file={7} isWatched={false} />)
  await act(() => new Promise(done => void setTimeout(done, 50)))
  expect(requests).toEqual([])
  rerender(<Rate hash='b' file={7} />)
  await screen.findByText('5000')
  rerender(<Rate hash='a' file={1} />)
  rerender(<Rate hash='b' file={7} />)
  await screen.findByText('5000')
  expect(requests).toHaveLength(1)

  // nothing is kept about a torrent that is gone
  rememberBitRates([])
  rerender(<Rate hash='a' />)
  await screen.findByText('0')
})

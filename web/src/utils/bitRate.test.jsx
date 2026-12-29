import axios from 'axios'
import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act } from 'react-dom/test-utils'
import { QueryClient, QueryClientProvider } from 'react-query'

import { rememberBitRates, useBitRate } from './bitRate'

jest.mock('axios')

const Rate = ({ hash, fileId }) => useBitRate(hash, fileId)

test('the bit rate is remembered from the preload, or asked for once', async () => {
  const container = document.createElement('div')
  const client = new QueryClient()
  const show = async (hash, fileId) => {
    await act(async () => {
      mountComponent(
        <QueryClientProvider client={client}>
          <Rate hash={hash} fileId={fileId} />
        </QueryClientProvider>,
        container,
      )
    })
    // react-query tells of an answer a little later
    await act(async () => {
      await new Promise(resolve => {
        setTimeout(resolve, 10)
      })
    })
    return container.textContent
  }
  axios.get.mockResolvedValue({ data: { format: { bit_rate: '5000' } } })
  rememberBitRates([{ hash: 'a', bit_rate: '4000' }, { hash: 'b' }])
  // the preload is over
  rememberBitRates([{ hash: 'a' }, { hash: 'b' }])

  expect(await show('a', 1)).toBe('4000')
  expect(await show('b')).toBe('0')
  expect(axios.get).not.toHaveBeenCalled()
  expect(await show('b', 7)).toBe('5000')
  expect(await show('a', 1)).toBe('4000')
  expect(await show('b', 7)).toBe('5000')
  expect(axios.get).toHaveBeenCalledTimes(1)
  expect(axios.get.mock.calls[0][0]).toContain('/ffp/b/7')
  unmountComponentAtNode(container)
})

import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'
import axios from 'axios'
import { QueryClient, QueryClientProvider } from 'react-query'

import CloseServer from './CloseServer'
import Logs from './Logs'

jest.mock('axios')
jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({ useTranslation: () => ({ t: key => key }) }))
jest.mock('style/CustomMaterialUiStyles', () => ({
  StyledDialog: () => null,
  StyledMenuButtonWrapper: ({ children }) => <button type='button'>{children}</button>,
}))
jest.mock('utils/useOnStandaloneAppOutsideClick', () => () => null)

let container
const settle = () =>
  act(async () => {
    await new Promise(resolve => {
      setTimeout(resolve, 0)
    })
  })
const render = async element => {
  act(() => {
    mountComponent(<QueryClientProvider client={new QueryClient()}>{element}</QueryClientProvider>, container)
  })
  await settle()
}

beforeEach(() => {
  container = document.createElement('div')
  document.body.appendChild(container)
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
  delete global.fetch
  jest.resetAllMocks()
})

test('the log is asked for only while it is open, and is searched by the server', async () => {
  const entries = [{ time: '2026-12-28T10:00:00.000Z', level: 'warn', sub: 'engine', line: 'no peers' }]
  axios.get.mockResolvedValue({ data: { level: 'info', subsystems: ['engine'], entries } })
  await render(<Logs />)
  expect(axios.get).not.toHaveBeenCalled()

  act(() => Simulate.click(container.querySelector('[role="button"]')))
  await settle()
  const [address, { params }] = axios.get.mock.calls[0]
  expect(address).toMatch(/\/logs$/)
  expect(params).toEqual({ level: 'debug', sub: '', q: '', limit: 500 })
  expect(document.querySelector('pre').textContent).toBe('no peers')
  expect(document.querySelector('a[href$="/logs/download"]')).not.toBeNull()

  const search = document.querySelector('input[type="text"]')
  search.value = 'peer'
  act(() => Simulate.change(search))
  await settle()
  expect(axios.get.mock.calls.pop()[1].params.q).toBe('peer')
})

test.each([
  [false, false],
  [true, true],
  [undefined, true],
])('the button to stop the server: shutdown_enabled %s', async (allowed, isShown) => {
  global.fetch = jest.fn(() =>
    Promise.resolve({ ok: true, json: () => Promise.resolve({ shutdown_enabled: allowed }) }),
  )
  await render(<CloseServer />)
  expect(Boolean(container.querySelector('button'))).toBe(isShown)
})

import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'
import { measureDownload, measurePing } from 'utils/speedTest'

import { shareOf } from './Gauge'

import SpeedTest from '.'

jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({ useTranslation: () => ({ t: key => key }) }))
jest.mock('utils/speedTest', () => ({ DURATION: 10000, measurePing: jest.fn(), measureDownload: jest.fn() }))

let container
let finish
let report
const button = name =>
  Array.from(document.querySelectorAll('button')).find(
    element => element.textContent === name || element.getAttribute('aria-label') === name,
  )
const click = name => act(async () => Simulate.click(button(name)))
const dialog = () => document.querySelector('[role=dialog]')

beforeEach(async () => {
  measurePing.mockReset().mockResolvedValue({ ping: 3.21, jitter: 0.5 })
  measureDownload.mockReset().mockImplementation(
    (signal, onProgress) =>
      new Promise((resolve, reject) => {
        report = onProgress
        finish = resolve
        signal.addEventListener('abort', () => reject(new Error('aborted')))
      }),
  )
  container = document.createElement('div')
  document.body.appendChild(container)
  act(() => {
    mountComponent(<SpeedTest />, container)
  })
  await act(async () => Simulate.click(container.querySelector('.MuiListItem-button')))
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
})

test('the dial gives slow connections room', () => {
  expect([0, 5, 7.5, 100, 2500, 9000].map(shareOf)).toEqual([0, 0.125, 0.1875, 0.5, 1, 1])
})

test('the speed is shown while it is measured, and the result after that', async () => {
  await click('SpeedTestRun')
  expect(dialog().textContent).toContain('3.2 SpeedTester.Ms')
  act(() => report({ time: 5000, speed: 45.678, received: 5 * 1024 * 1024 }))
  expect(dialog().textContent).toContain('45.68')
  expect(dialog().textContent).toContain('5 MB')
  expect(document.querySelector('[role=status]')).toBeNull()

  await act(async () => finish({ time: 10000, speed: 940.44, received: 2 * 1024 ** 3 }))
  expect(document.querySelector('[role=status]').textContent).toBe('940.4Mbps')
  await click('SpeedTester.Again')
  expect(measureDownload).toHaveBeenCalledTimes(2)
})

test('it can be stopped, and stops when it is closed', async () => {
  await click('SpeedTestRun')
  expect(dialog().textContent).toContain('SpeedTester.Ms')
  await click('Cancel')
  expect(dialog().textContent).not.toContain('SpeedTester.Ms')
  expect(measureDownload.mock.calls[0][0].aborted).toBe(true)
  expect(document.querySelector('[role=alert]')).toBeNull()

  await click('SpeedTestRun')
  await click('Close')
  expect(measureDownload.mock.calls[1][0].aborted).toBe(true)
})

test('a server that does not answer is an error', async () => {
  measurePing.mockRejectedValue(new Error('offline'))
  await click('SpeedTestRun')
  expect(document.querySelector('[role=alert]').textContent).toBe('SpeedTestError')
  expect(button('SpeedTestRun')).toBeTruthy()
})

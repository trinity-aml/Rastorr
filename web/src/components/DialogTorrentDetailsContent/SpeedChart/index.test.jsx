import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'
import getStyledComponentsTheme from 'style/getStyledComponentsTheme'
import { ThemeProvider } from 'styled-components'

import SpeedChart from '.'

jest.mock('i18n', () => ({ t: key => key }))
jest.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key, values) => (values ? `${key} ${values.number}` : key) }),
}))
jest.mock('react-measure', () => {
  const { useEffect } = jest.requireActual('react')
  return ({ children, onResize }) => {
    // eslint-disable-next-line react-hooks/exhaustive-deps
    useEffect(() => onResize({ bounds: { width: 442 } }), [])
    return children({ measureRef: () => {} })
  }
})

let container
const history = [0, 60, 120, 121].map(second => ({ time: second * 1000, down: second * 1e5, up: 1e5 }))
const render = props =>
  act(() => {
    mountComponent(
      <ThemeProvider theme={getStyledComponentsTheme('light')}>
        <SpeedChart history={history} {...props} />
      </ThemeProvider>,
      container,
    )
  })
const plot = () => container.querySelector('[role=slider]')

beforeEach(() => {
  container = document.createElement('div')
  document.body.appendChild(container)
})
afterEach(() => {
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
})

test('there is no chart without speeds', () => {
  render({ history: [] })
  expect(container.textContent).toBe('')
})

test('the speed under the pointer is shown, and by the arrow keys', () => {
  render()
  expect(container.querySelector('.line.down').getAttribute('d').match(/M/g)).toHaveLength(3)
  expect(container.querySelector('.bitrate')).toBeNull()
  expect(plot().getAttribute('aria-valuetext')).toBe('Now, DownloadSpeed 97 Mbps, UploadSpeed 800 kbps')

  // the plot is 360 wide: two pixels are a second
  act(() => Simulate.pointerMove(plot(), { clientX: 76 + 360 - 2 * 58 }))
  expect(container.textContent).toContain('SecondsAgo 61')
  expect(container.textContent).toContain('48 Mbps DownloadSpeed')
  expect(plot().getAttribute('aria-valuenow')).toBe('-61')
  act(() => Simulate.pointerLeave(plot()))
  expect(container.textContent).not.toContain('SecondsAgo')

  act(() => Simulate.keyDown(plot(), { key: 'ArrowLeft' }))
  expect(plot().getAttribute('aria-valuetext')).toContain('SecondsAgo 1,')
})

test('the bit rate of the film is part of the chart', () => {
  render({ bitRate: 150e6 })
  expect(container.querySelector('.bitrate-name').textContent).toBe('BitRate 150 Mbps')
  // the axis reaches it
  expect(container.querySelector('svg').textContent).toContain('200 Mbps')
})

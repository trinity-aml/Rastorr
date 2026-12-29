import { render as mountComponent, unmountComponentAtNode } from 'react-dom'
import { act, Simulate } from 'react-dom/test-utils'

import LanguageMenu from './LanguageMenu'

import { readdirSync } from 'fs'

const mockChange = jest.fn()
jest.mock('react-i18next', () => ({ useTranslation: () => ({ t: key => key }) }))
jest.mock('utils/useChangeLanguage', () => () => ['ru', mockChange])
jest.mock('./App/style', () => ({
  HeaderToggle: ({ as, children, ...props }) => (
    <button type='button' {...props}>
      {children}
    </button>
  ),
}))

test('all languages of the page are in the menu', () => {
  const container = document.createElement('div')
  document.body.appendChild(container)
  act(() => {
    mountComponent(<LanguageMenu />, container)
  })
  const button = container.querySelector('button')
  expect(button.textContent).toBe('RU')
  act(() => Simulate.click(button))
  const items = Array.from(document.querySelectorAll('[role="menuitem"]'))
  expect(items).toHaveLength(readdirSync('src/locales').length)
  expect(items.filter(item => item.className.includes('Mui-selected')).map(item => item.textContent)).toEqual([
    'Русский',
  ])
  act(() => Simulate.click(items[0]))
  expect(mockChange).toHaveBeenCalledWith('en')
  act(() => {
    unmountComponentAtNode(container)
  })
  container.remove()
})

import { fireEvent, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { vi } from 'vitest'

import { show, t } from '~/test/tools'
import { Dialog } from './Dialog'
import { Menu } from './Menu'
import { Tabs } from './parts'
import { useApplyTheme, useTheme } from './theme'
import { useWidth } from './useWidth'

const Page = () => {
  const [isOpen, setIsOpen] = useState(false)
  return (
    <>
      <button type='button' onClick={() => setIsOpen(true)}>
        open
      </button>
      {isOpen && (
        <Dialog title='Question' onClose={() => setIsOpen(false)}>
          <input data-first aria-label='field' />
        </Dialog>
      )}
    </>
  )
}

test('a dialog takes the focus, keeps it, and gives it back', async () => {
  show(<Page />)
  const button = screen.getByRole('button', { name: 'open' })
  await userEvent.click(button)
  expect(document.activeElement).toBe(screen.getByLabelText('field'))
  expect(document.documentElement.style.overflow).toBe('hidden')
  await userEvent.tab()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: t('Close') }))
  await userEvent.tab()
  expect(document.activeElement).toBe(screen.getByLabelText('field'))
  await userEvent.keyboard('{Escape}')
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(document.activeElement).toBe(button)
  expect(document.documentElement.style.overflow).toBe('')
})

test('a menu is used with the arrows', async () => {
  const choose = vi.fn()
  show(<Menu label='more' items={[{ label: 'one' }, false, { label: 'two', onClick: choose }, { label: 'three' }]} />)
  await userEvent.click(screen.getByRole('button', { name: 'more' }))
  expect(document.activeElement?.textContent).toBe('one')
  await userEvent.keyboard('{ArrowUp}')
  expect(document.activeElement?.textContent).toBe('three')
  await userEvent.keyboard('{ArrowUp}{Enter}')
  expect(choose).toHaveBeenCalledTimes(1)
  expect(screen.queryByRole('menu')).toBeNull()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'more' }))
})

test('tabs are changed with the arrows', () => {
  const open = vi.fn()
  show(
    <Tabs
      label='tabs'
      open='a'
      onOpen={open}
      tabs={[
        { id: 'a', name: 'A' },
        { id: 'b', name: 'B' },
      ]}
    />,
  )
  fireEvent.keyDown(screen.getByRole('tab', { name: 'A' }), { key: 'ArrowRight' })
  expect(open).toHaveBeenCalledWith('b')
})

test('the look follows the choice, or the system', async () => {
  const Look = () => {
    useApplyTheme()
    const { setMode } = useTheme()
    return (
      <button type='button' onClick={() => setMode('dark')}>
        dark
      </button>
    )
  }
  show(<Look />)
  expect(document.documentElement.dataset.theme).toBe('light')
  await userEvent.click(screen.getByRole('button', { name: 'dark' }))
  await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'))
})

test('a width is also known where the browser cannot watch elements', () => {
  vi.stubGlobal('ResizeObserver', undefined)
  const Box = () => {
    const [ref, width] = useWidth<HTMLDivElement>()
    return <div ref={ref}>{width}</div>
  }
  const width = vi.spyOn(Element.prototype, 'clientWidth', 'get').mockReturnValue(300)
  show(<Box />)
  expect(screen.getByText('300')).toBeTruthy()
  width.mockReturnValue(200)
  fireEvent(window, new Event('resize'))
  expect(screen.getByText('200')).toBeTruthy()
  width.mockRestore()
  vi.unstubAllGlobals()
})

import { copyText } from '~/lib/copy'
import i18n from '~/i18n'
import { createStore } from './store'

const TIME = 3500

const texts = createStore<{ id: number; text: string }[]>([])
let last = 0

// Says something for a moment
export const toast = (text: string) => {
  const id = (last += 1)
  texts.set([...texts.get().slice(-2), { id, text }])
  window.setTimeout(() => texts.set(texts.get().filter(item => item.id !== id)), TIME)
}

export const copyAndTell = async (text: string) => toast(i18n.t((await copyText(text)) ? 'Copied' : 'CopyFailed'))

export const Toasts = () => (
  <div className='toasts' role='status' aria-live='polite'>
    {texts.use().map(({ id, text }) => (
      <div key={id} className='toast'>
        {text}
      </div>
    ))}
  </div>
)

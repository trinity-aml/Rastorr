import './polyfills'
import '@fontsource-variable/onest/wght.css'
import './styles/tokens.css'
import './styles/base.css'
import './ui/ui.css'
import './i18n'

import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { createRoot } from 'react-dom/client'

import { App } from './App'

const client = new QueryClient({
  defaultOptions: {
    // the server is often in a network without internet, where browsers say that they are offline
    queries: { networkMode: 'always', refetchOnWindowFocus: false, retry: 1 },
    mutations: { networkMode: 'always' },
  },
})

createRoot(document.getElementById('root')!).render(
  <QueryClientProvider client={client}>
    <App />
  </QueryClientProvider>,
)

import type { Torrent } from '~/lib/types'
import { createStore } from '~/ui/store'

// Questions and forms about a torrent, asked in one place for all cards
export const deleting = createStore<string[] | null>(null)

export type Editing = Pick<Torrent, 'hash' | 'title' | 'name' | 'poster' | 'category'>
export interface Adding {
  // what the system has opened the page with
  source?: string
  files?: File[]
  // changes this one
  torrent?: Editing
}
export const adding = createStore<Adding | null>(null)

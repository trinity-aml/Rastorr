import copy from 'copy-to-clipboard'

import { playersOfSystem } from './ExternalPlayers'
import { externalLink } from './MediaBase'
import { usePlayerPreference } from './PlayerPreferences'

export const PLAY_ACTION = 'playAction'
export const COPY_LINK = 'copy'

// What the button Play of a torrent does: '' is the player of the page, `COPY_LINK` copies the link of
// the file, everything else is the name of a program.
export const usePlayAction = () => {
  const action = usePlayerPreference(PLAY_ACTION, '')
  const isKnown = action === COPY_LINK || playersOfSystem().some(({ name }) => name === action)
  return isKnown ? action : ''
}

export const playOutside = (action, link, base) => {
  if (action === COPY_LINK) {
    copy(externalLink(link, base).toString())
    return
  }
  window.location.href = playersOfSystem()
    .find(({ name }) => name === action)
    .file(link, base)
}

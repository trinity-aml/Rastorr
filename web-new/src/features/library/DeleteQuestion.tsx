import { useTranslation } from 'react-i18next'

import { changeTorrents, useTorrents } from '~/lib/torrents'
import { Question } from '~/ui/Dialog'
import { go, useRoute } from '~/ui/router'
import { deleting } from './actions'
import { selection } from './filters'

export const DeleteQuestion = () => {
  const { t } = useTranslation()
  const [view, opened] = useRoute()
  const { torrents } = useTorrents()
  const hashes = deleting.use()
  if (!hashes) return null
  const only = hashes.length === 1 ? torrents?.find(({ hash }) => hash === hashes[0]) : undefined

  return (
    <Question
      title={only ? t('DeleteTorrent?') : t('DeleteSelected?', { number: hashes.length })}
      text={only?.title || only?.name}
      action={t('Delete')}
      onClose={() => deleting.set(null)}
      onYes={() => {
        void changeTorrents('rem', hashes)
        selection.set(null)
        if (view === 'torrent' && hashes.includes(opened)) go()
      }}
    />
  )
}

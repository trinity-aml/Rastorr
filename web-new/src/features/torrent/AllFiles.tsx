import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { formatSize } from '~/lib/format'
import { fileLink } from '~/lib/players'
import type { TorrentFile } from '~/lib/types'
import { Icon } from '~/ui/Icon'
import { Menu } from '~/ui/Menu'
import { copyAndTell } from '~/ui/toast'
import { allFolders, buildTree, firstOpen, treeRows } from './tree'

// Everything in a torrent, also what cannot be played
export const AllFiles = ({ hash, files }: { hash: string; files: TorrentFile[] }) => {
  const { t } = useTranslation()
  const tree = useMemo(() => buildTree(files), [files])
  // the paths of the open folders, as soon as the user has changed them
  const [chosen, setChosen] = useState<Set<string>>()
  const open = useMemo(() => chosen || new Set(firstOpen(tree)), [chosen, tree])

  const toggle = (path: string) => {
    const next = new Set(open)
    if (!next.delete(path)) next.add(path)
    setChosen(next)
  }
  const copyItems = (name: string, path: string) => [
    { label: t('CopyName'), icon: 'copy' as const, onClick: () => void copyAndTell(name) },
    { label: t('CopyPath'), icon: 'copy' as const, onClick: () => void copyAndTell(path) },
  ]

  return (
    <section className='box'>
      <div className='row tree-head'>
        <p className='grow soft'>
          {t('FilesCount', { number: files.length })} · {formatSize(tree.size)}
        </p>
        {tree.folders.size > 0 && (
          <>
            <button
              type='button'
              className='button button-small'
              onClick={() => setChosen(new Set(allFolders(tree).map(({ path }) => path)))}
            >
              {t('ExpandAll')}
            </button>
            <button type='button' className='button button-small' onClick={() => setChosen(new Set())}>
              {t('CollapseAll')}
            </button>
          </>
        )}
      </div>

      <ul className='tree'>
        {treeRows(tree, open).map(row => {
          const indent = { paddingLeft: Math.min(row.depth, 8) * 22 }
          if (row.kind === 'folder') {
            const { folder, isOpen } = row
            return (
              <li key={`folder ${folder.path}`} className='tree-row' style={indent}>
                <button type='button' className='tree-name' aria-expanded={isOpen} onClick={() => toggle(folder.path)}>
                  <Icon name={isOpen ? 'down' : 'next'} />
                  <Icon name='folder' />
                  <span>
                    {folder.name} <small>({folder.count})</small>
                  </span>
                </button>
                <small>{formatSize(folder.size)}</small>
                <Menu label={`${folder.name}: ${t('Actions')}`} items={copyItems(folder.name, folder.path)} />
              </li>
            )
          }
          const { file } = row
          return (
            <li key={file.id} className='tree-row' style={indent}>
              <span className='tree-name tree-file'>
                <Icon name='file' />
                <span>{file.name}</span>
              </span>
              <small>{formatSize(file.size)}</small>
              <Menu
                label={`${file.name}: ${t('Actions')}`}
                items={[
                  { label: t('Download'), icon: 'download', href: fileLink(hash, file), download: file.name },
                  ...copyItems(file.name, file.path),
                ]}
              />
            </li>
          )
        })}
      </ul>
    </section>
  )
}

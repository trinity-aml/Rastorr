import type { TorrentFile } from '~/lib/types'

export interface Folder {
  name: string
  path: string
  folders: Map<string, Folder>
  files: { id: number; name: string; path: string; size: number }[]
  size: number
  count: number
}

export type Row =
  | { kind: 'folder'; depth: number; folder: Folder; isOpen: boolean }
  | { kind: 'file'; depth: number; file: Folder['files'][number] }

const newFolder = (name: string, path: string): Folder => ({
  name,
  path,
  folders: new Map(),
  files: [],
  size: 0,
  count: 0,
})

export const buildTree = (files: TorrentFile[]) => {
  const root = newFolder('', '')
  files.forEach(({ id, path, length = 0 }) => {
    const parts = path.split(/[\\/]+/).filter(Boolean)
    const name = parts.pop() || String(id)
    let place = root
    place.size += length
    place.count += 1
    parts.forEach((part, index) => {
      if (!place.folders.has(part)) place.folders.set(part, newFolder(part, parts.slice(0, index + 1).join('/')))
      place = place.folders.get(part)!
      place.size += length
      place.count += 1
    })
    place.files.push({ id, name, path: [...parts, name].join('/'), size: length })
  })
  return root
}

export const allFolders = (root: Folder): Folder[] =>
  [...root.folders.values()].flatMap(folder => [folder, ...allFolders(folder)])

// At first the folders of the first level are open, and those that are the only thing in an open one.
export const firstOpen = (root: Folder, isOpen = true, depth = 0): string[] =>
  [...root.folders.values()].flatMap(folder => {
    const isFolderOpen = !depth || (isOpen && root.folders.size === 1 && !root.files.length)
    return [...(isFolderOpen ? [folder.path] : []), ...firstOpen(folder, isFolderOpen, depth + 1)]
  })

const byName = (a: { name: string }, b: { name: string }) =>
  a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })

export const treeRows = (root: Folder, open: Set<string>, depth = 0): Row[] => [
  ...[...root.folders.values()].sort(byName).flatMap((folder): Row[] => {
    const isOpen = open.has(folder.path)
    return [{ kind: 'folder', depth, folder, isOpen }, ...(isOpen ? treeRows(folder, open, depth + 1) : [])]
  }),
  ...[...root.files].sort(byName).map((file): Row => ({ kind: 'file', depth, file })),
]

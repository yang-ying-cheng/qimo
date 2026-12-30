import type { OpenMode } from './note'

export interface LocalFolder {
  id: string
  name: string
  path: string
}

export interface FolderNavigation {
  roots: LocalFolder[]
  current?: LocalFolder
  file?: string
  onPick: () => void
  onSelect: (folder: LocalFolder) => void
  onRemove: (folder: LocalFolder) => void
  onImport: (folder?: LocalFolder) => void
  onOpenFile: (path: string, mode?: OpenMode) => void
  onFail: (reason: unknown) => void
  subscribe: (handler: (paths: string[]) => void) => () => void
}

export interface Book {
  id: number
  name: string
}

export interface Doc {
  id: number
  baseId: number
  parentId: number | null
  title: string
  hasChildren: boolean
  lastOpenedAt: number | null
}

export interface Workspace {
  books: Book[]
  baseId: number | null
  activeId: number | null
  docs: Doc[]
  ancestors: Doc[]
}

export interface ResultDoc extends Doc {
  path: string
  snippet: string
}

export interface Move {
  id: number
  parentId: number | null
  beforeId?: number
  afterId?: number
}

export type Panel = 'search' | 'recent' | 'trash' | 'settings' | 'shortcuts'
export type Theme = 'system' | 'light' | 'dark'

export interface Body {
  content: string
  tag: string | null
}

export interface Book {
  id: number
  name: string
  hasIcon?: boolean
  hasDocuments: boolean
  iconVersion?: number
}

export interface HomeView {
  scrollTop: number
  overview?: { documents: number; characters: number; updatedAt: number | null }
}

export interface Doc {
  id: number
  baseId: number
  parentId: number | null
  title: string
  hasChildren: boolean
  lastOpenedAt: number | null
  updatedAt: number
}

export interface Workspace {
  books: Book[]
  baseId: number | null
  activeId: number | null
  docs: Doc[]
  ancestors: Doc[]
  initialChildren?: Doc[]
}

interface ImportCounts {
  name: string
  documents: number
  images: number
  attachments: number
  reused: number
  bytes: number
}

export interface ImportProgress extends ImportCounts {
  stage: string
  current: string
  done: number
  total: number
}

export interface ImportResult extends ImportCounts {
  baseId: number | null
  focusId: number
  groups: number
  skipped: { title: string; reason: string; unsupported: boolean }[]
  missingImages: number
  missingAttachments: number
  warnings: string[]
}

export type ImportStatus = ImportProgress | (ImportResult & { openError?: string }) | { error: string }

export type DocumentOutput = 'md' | 'pdf' | 'print'
export type ExportFormat = 'folder' | 'zip' | 'pdf'
export type ResourceLayout = 'shared' | 'directory' | 'document'

interface ExportCounts {
  done: number
  images: number
  attachments: number
}

export interface ExportProgress extends ExportCounts {
  total: number
  title: string
  stage?: string
  step?: number
  steps?: number
}

export interface ExportResult extends ExportCounts {
  path: string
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

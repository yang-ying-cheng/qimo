import { useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { externalStore } from './externalStore'
import type { LocalFolder } from './folderTypes'
import type { Note, NoteRef } from './note'
import { recentFiles } from './note'
import type { ResultDoc } from './types'

export { markSearch } from './searchLocation'

export interface SearchMatch {
  term: string
  draft?: boolean
  image?: string
  occurrence?: number
}
export type SearchHit = Note & SearchMatch & {
  location: string
  updatedAt: number
  snippet: string
  matched: string
}
export interface SearchPreferences {
  scope: string
  history: boolean
  folders: boolean
  ocr: boolean
  paused: boolean
}
export interface SearchStatus {
  running: boolean
  done: number
  indexed: number
  recognized: number
  pending: number
  failed: number
  bytes: number
  error?: string
}

export const preferences = externalStore<SearchPreferences>({
  scope: 'all',
  history: true,
  folders: true,
  ocr: false,
  paused: false,
})
export const enhancedSearch = externalStore(false)

const historyKey = 'qimo-search-history'
function loadHistory() {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(historyKey) ?? '[]')
    if (Array.isArray(saved)) return saved.filter((v): v is string => typeof v === 'string').slice(0, 15)
  } catch {}
  return []
}
export const history = externalStore(loadHistory())
export function remember(list: string[]) {
  const next = preferences.get().history ? list.slice(0, 15) : []
  history.set(next)
  try {
    if (next.length) localStorage.setItem(historyKey, JSON.stringify(next))
    else localStorage.removeItem(historyKey)
  } catch {}
}

export async function saveSearchSettings(next: SearchPreferences, action = '') {
  await invoke('search_index_control', { preferences: next, action })
  preferences.set(next)
  if (!next.history) remember([])
}

const documents = new Set<number>()
const folders = new Map<string, Set<string> | null>()
let timer = 0
let refresh = false

function enqueue() {
  if (timer || !enhancedSearch.get()) return
  timer = window.setTimeout(() => {
    timer = 0
    const update = (change: object) => invoke('search_changed', { change }).catch(console.warn)
    if (refresh || documents.size > 100) void update({})
    else for (const id of documents) void update({ id })
    for (const [folderId, paths] of folders) {
      void update({ folderId, paths: paths && paths.size <= 512 ? [...paths] : [] })
    }
    documents.clear()
    folders.clear()
    refresh = false
  }, 240)
}

export function indexChanged(folderId?: string, paths?: string[]) {
  window.dispatchEvent(new CustomEvent('qimo-index-change', { detail: { folderId, paths } }))
  if (!enhancedSearch.get()) return
  if (!folderId) refresh = true
  else if (!paths?.length) folders.set(folderId, null)
  else if (folders.get(folderId) !== null) {
    const pending = folders.get(folderId) ?? new Set()
    for (const path of paths) pending.add(path)
    folders.set(folderId, pending.size > 512 ? null : pending)
  }
  enqueue()
}

export function indexDocument(id: number) {
  window.dispatchEvent(new CustomEvent('qimo-index-change', { detail: { id } }))
  if (!enhancedSearch.get()) return
  documents.add(id)
  enqueue()
}

export function useSearchIndex(roots: LocalFolder[], currentFolderId?: string) {
  const key = roots.map(({ id }) => id).join('/')
  useEffect(() => {
    let active = true
    void invoke<SearchPreferences>('search_preferences').then((value) => {
      if (!active || !value) return
      preferences.set(value)
      enhancedSearch.set(true)
      if (!value.history) remember([])
      return invoke('search_changed', { change: { roots: true } })
    }).catch(() => {})
    return () => { active = false }
  }, [key])

  const enabled = enhancedSearch.useValue()
  useEffect(() => {
    if (enabled) void invoke('search_changed', { change: { watch: currentFolderId ?? '' } }).catch(console.warn)
  }, [enabled, currentFolderId])

  useEffect(() => {
    function changed(event: Event) {
      const { changes } = (event as CustomEvent<{ changes: { from?: NoteRef; to?: NoteRef }[] }>).detail
      const files = new Map<string, Set<string>>()
      const ids = new Set<number>()
      for (const { from, to } of changes) {
        for (const note of [from, to]) {
          if (note?.folderId) {
            const paths = files.get(note.folderId) ?? new Set<string>()
            if (paths.size <= 512) paths.add(note.path)
            files.set(note.folderId, paths)
          } else if (note?.id && ids.size <= 100) ids.add(note.id)
        }
      }
      if (ids.size > 100) indexChanged()
      else for (const id of ids) indexDocument(id)
      for (const [folderId, paths] of files) indexChanged(folderId, paths.size > 512 ? [] : [...paths])
    }
    window.addEventListener('qimo-batch-changed', changed)
    return () => window.removeEventListener('qimo-batch-changed', changed)
  }, [])
}

export interface SearchFilter {
  scope: string
  sort: string
  field: string
  folderId?: string
  baseId?: number
  directory?: string
  since?: number
  all?: boolean
}
export function searchNotes(query: string, offset: number, filter: SearchFilter & { all: true }): Promise<Note[]>
export function searchNotes(query: string, offset: number, filter: SearchFilter): Promise<SearchHit[]>
export async function searchNotes(query: string, offset: number, filter: SearchFilter): Promise<Note[]> {
  if (enhancedSearch.get()) {
    const recent = filter.sort === 'recent' ? recentFiles.get() : undefined
    return invoke('search_notes', { query, offset, filter: { ...filter, recent } })
  }
  const docs = await invoke<ResultDoc[]>('search_documents', { query, offset })
  return docs.map(({ id, title, baseId, path, snippet, updatedAt }) => ({
    id, title, baseId, location: path, snippet, updatedAt, term: query, matched: '',
  }))
}

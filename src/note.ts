import { externalStore } from './externalStore'

export type NoteRef =
  | { id: number; folderId?: never; path?: never }
  | { id?: never; folderId: string; path: string }
export type Note = NoteRef & { title: string; baseId?: number; subtitle?: string }
export type OpenMode = 'current' | 'new' | 'background'
export interface NoteLocation {
  heading?: string
  blockId?: string
  query?: string
  image?: string
  offset?: number
  occurrence?: number
  draft?: boolean
}

export function noteKey(note: NoteRef) {
  return note.id !== undefined ? 'd:' + note.id : 'f:' + note.folderId + '/' + note.path
}

export const currentNote = externalStore<Note | undefined>(undefined)
export const requestedNote = externalStore<{ target: NoteRef; mode: OpenMode; locate?: NoteLocation } | undefined>(undefined)

export function openNote(target: NoteRef | Note, mode: OpenMode = 'current', locate?: NoteLocation) {
  requestedNote.set({ target, mode, locate })
}

export type RecentFile = Note & { folderId: string; path: string; lastOpenedAt: number }

function loadFiles(): RecentFile[] {
  try {
    const data = JSON.parse(localStorage.getItem('recentFiles') || '[]')
    return data.filter((item: RecentFile) => item.folderId && item.path && item.lastOpenedAt).slice(0, 500)
  } catch {
    return []
  }
}

export const recentFiles = externalStore(loadFiles())
export function saveRecent(files: RecentFile[]) {
  recentFiles.set(files.slice(0, 500))
  try {
    localStorage.setItem('recentFiles', JSON.stringify(recentFiles.get()))
  } catch {
    // A full preferences store must never block saving or switching a file.
  }
}

export function remapRecent(changes: { from?: NoteRef; to?: NoteRef }[]) {
  const files = recentFiles.get()
  if (!files.length) return
  const keys = new Map(files.map((file) => [noteKey(file), file]))
  let touched = false
  for (const { from, to } of changes) {
    if (from?.folderId === undefined) continue
    const key = noteKey(from)
    const file = keys.get(key)
    if (!file) continue
    touched = true
    if (to?.folderId === undefined) keys.delete(key)
    else {
      const folder = file.subtitle?.split('/')[0]
      keys.set(key, {
        ...file, ...to,
        title: to.path.split('/').pop()!,
        subtitle: folder ? folder + '/' + to.path : to.path,
      })
    }
  }
  if (touched) saveRecent([...keys.values()])
}

export function noteSaved(detail: NoteRef) {
  window.dispatchEvent(new CustomEvent('qimo-note-saved', { detail }))
}

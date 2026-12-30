import { Channel, invoke } from '@tauri-apps/api/core'
import { externalStore } from './externalStore'
import { noteKey, type NoteRef, type Note } from './note'
import type { ExportFormat, ExportProgress } from './types'

export type BatchAction = 'move' | 'copy' | 'rename' | 'replace' | 'check' | 'delete' | 'export' | 'newFile' | 'newFolder'
export type BatchScope = { baseId?: number; folderId?: string }
export type BatchSelection = BatchScope & { all: boolean; notes: Note[]; label?: string }
export interface BatchOptions {
  base?: number
  parent?: number
  directory?: string
  name?: string
  find?: string
  replacement?: string
  prefix?: string
  suffix?: string
  start?: number
  number?: number
  regex?: boolean
  sensitive?: boolean
  code?: boolean
  titles?: boolean
  subtree?: boolean
  incoming?: boolean
  format?: ExportFormat
}

export interface BatchResult {
  action: BatchAction
  changed: number
  total: number
  changes: { from?: NoteRef; to?: NoteRef; title?: string }[]
  token: string
  examples: string[]
  warning?: string
  exported?: string
}

export type BatchTarget = { id?: number; title: string; path?: string }
export interface BatchRequest {
  groups: BatchSelection[]
  action?: BatchAction
  options?: BatchOptions
  destination?: string
}

export const batchRequest = externalStore<BatchRequest | undefined>(undefined)

export function manageSelection(selection: BatchSelection, action?: BatchAction, options?: BatchOptions, destination?: string) {
  batchRequest.set({ groups: [selection], action, options, destination })
}

// Do not silently turn a file-system operation into a database import. Mixed
// search selections are offered as independent, clearly named transactions.
export function openBatch(notes: Note[]) {
  const sources = new Map<string, BatchSelection>()
  const keys = new Set<string>()
  for (const note of notes) {
    if (keys.has(noteKey(note))) continue
    keys.add(noteKey(note))
    const source = note.folderId ?? ''
    let group = sources.get(source)
    if (!group) {
      group = {
        folderId: note.folderId,
        label: source ? note.subtitle || note.path || '本地文件夹' : '知识库',
        all: false, notes: [],
      }
      sources.set(source, group)
    }
    group.notes.push(note)
  }
  if (sources.size) batchRequest.set({ groups: [...sources.values()] })
}

export function newFile(folderId: string, parent: string) {
  manageSelection({ folderId, all: false, notes: [] }, 'newFile', { directory: parent })
}

export function newFolder(folderId: string, parent: string) {
  manageSelection({ folderId, all: false, notes: [] }, 'newFolder', { directory: parent })
}

export function revealPath(folderId: string, path: string, copy = false) {
  return invoke<void>('batch_reveal', { folderId, path, copy })
}

export function listTargets(scope: BatchScope, destination: BatchOptions, offset: number, limit: number, range = false) {
  const page = {
    folderId: scope.folderId,
    base: destination.base,
    parent: destination.parent,
    directory: destination.directory,
    offset, limit, range,
  }
  return invoke<BatchTarget[]>('batch_targets', { page })
}

export function runBatch(selection: BatchSelection, action: BatchAction, options: BatchOptions,
  onUpdate: (progress: ExportProgress) => void, taskId: number, token?: string) {
  const { baseId, folderId, all } = selection
  const notes = selection.notes.map(({ id, folderId, path }) => id == null ? { folderId, path } : { id })
  const onProgress = new Channel<ExportProgress>()
  onProgress.onmessage = onUpdate
  return invoke<BatchResult>('batch_run', {
    request: { baseId, folderId, notes, all, action, options }, token, taskId, onProgress,
  })
}

export async function createLinkedFile(source: Extract<NoteRef, { path: string }>, title: string): Promise<NoteRef> {
  const directory = source.path.substring(0, source.path.lastIndexOf('/'))
  const result = await runBatch({ folderId: source.folderId, notes: [], all: false },
    'newFile', { directory, name: title }, () => {}, 0)
  const note = result.changes[0]?.to
  if (!note) throw new Error('未能创建 Markdown 文件')
  window.dispatchEvent(new CustomEvent('qimo-batch-changed', { detail: result }))
  return note
}

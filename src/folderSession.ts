import { createRef } from 'react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { noteSaved } from './note'
import { indexChanged } from './search'
import type { LocalFolder } from './folderTypes'

interface Source {
  text: string
  revision: string
}

export interface MarkdownFile extends Source {
  path: string
  anchor?: string
  editing: boolean
  source: boolean
  dirty: boolean
  failed: boolean
  conflict?: 'missing' | 'changed'
  // Changes only when a new source is installed, never on a save acknowledgement.
  generation: number
}

export interface MarkdownEditor {
  pendingInput: (drain?: boolean) => Promise<void> | undefined
  snapshot: () => Promise<string>
}

export type MarkdownInput = string | { generation: number; offset: number; checked: boolean }
export type Resolution = 'copy' | 'discard'
type Change = { id: string; paths: string[] }
const lastRoot = 'currentFolder'

export function createFolderSession(notify: (error: unknown) => void, refresh: () => void) {
  const editor = createRef<MarkdownEditor>()
  const state = {
    roots: [] as LocalFolder[],
    current: undefined as LocalFolder | undefined,
    file: undefined as MarkdownFile | undefined,
  }
  const subscribers = new Set<(paths: string[]) => void>()
  const cleanup: (() => void)[] = []
  let timer = 0
  let deadline = 0
  let writing: Promise<void> | undefined
  let readNumber = 0
  let generation = 0
  let edits = 0
  let composing = false
  let stopped = false

  function cancelTimers() {
    window.clearTimeout(timer)
    window.clearTimeout(deadline)
    deadline = 0
  }

  function setFile(path: string, source: Source & { anchor?: string }, previous?: MarkdownFile) {
    cancelTimers()
    composing = false
    readNumber++
    state.file = {
      ...source,
      path,
      editing: previous?.editing ?? false,
      source: previous?.source ?? false,
      dirty: false,
      failed: false,
      generation: ++generation,
    }
  }

  function read(path: string) {
    return invoke<Source>('read_markdown', { id: state.current!.id, path })
  }

  // FSEvents also reports our own atomic renames. Compare against the latest
  // acknowledged revision, including a write that finished during this read.
  async function reconcile(): Promise<void> {
    const file = state.file
    if (!file) return
    const token = ++readNumber
    if (writing) await writing.catch(() => {})
    if (token !== readNumber || file !== state.file) return
    try {
      const knownRevision = file.revision
      const source = await invoke<Source | { text: null; revision: string }>('read_markdown', {
        id: state.current!.id,
        path: file.path,
        knownRevision,
      })
      if (token !== readNumber || file !== state.file) return
      if (writing || knownRevision !== file.revision) return reconcile()
      if (source.text === null || source.revision === file.revision) {
        if (!file.conflict) return
        file.conflict = undefined
        if (file.dirty) schedule()
      } else if (file.dirty || composing || editor.current?.pendingInput()) {
        file.conflict = 'changed'
        cancelTimers()
      } else {
        setFile(file.path, source, file)
        noteSaved({ folderId: state.current!.id, path: file.path })
      }
    } catch (error) {
      if (token !== readNumber || file !== state.file) return
      if (!String(error).startsWith('MISSING:')) return notify(error)
      file.conflict = 'missing'
      cancelTimers()
    }
    refresh()
  }

  function changed({ id, paths }: Change) {
    indexChanged(id, paths)
    if (id !== state.current?.id) return
    subscribers.forEach((update) => update(paths))
    const path = state.file?.path
    if (path && (!paths.length || paths.some((p) => path === p || path.startsWith(p + '/'))))
      void reconcile()
  }

  async function init(onOpen: (folder: LocalFolder) => void) {
    if (!isTauri()) return
    async function bind<T>(event: string, fn: (payload: T) => void) {
      const stop = await listen<T>(event, ({ payload }) => fn(payload))
      if (stopped) stop()
      else cleanup.push(stop)
    }
    await Promise.all([
      bind<Change>('folder-changed', changed),
      bind<LocalFolder>('folder-opened', onOpen),
      bind<string>('folder-open-error', notify),
    ])
    const opened = await invoke<LocalFolder | null>('take_opened_folder')
    state.roots = await invoke<LocalFolder[]>('list_folders')
    if (opened) return opened
    return state.roots.find((folder) => folder.id === localStorage.getItem(lastRoot))
  }

  async function select(folder?: LocalFolder) {
    if (folder?.id === state.current?.id) return
    await flush()
    // A disconnected volume must still be removable from the sidebar.
    await invoke('watch_folder', { id: folder?.id ?? null }).catch(notify)
    readNumber++
    cancelTimers()
    state.file = undefined
    state.current = folder
    composing = false
    if (folder) localStorage.setItem(lastRoot, folder.id)
    else localStorage.removeItem(lastRoot)
  }

  async function open(path: string, folder = state.current, reload = false, anchor?: string) {
    if (!folder || (!reload && folder.id === state.current?.id && state.file?.path === path)) return
    const source = await invoke<Source>('read_markdown', { id: folder.id, path })
    if (state.current?.id !== folder.id) await select(folder)
    await flush()
    setFile(path, { ...source, anchor })
  }

  function schedule() {
    window.clearTimeout(timer)
    timer = window.setTimeout(saveOnIdle, 750)
    if (!deadline) deadline = window.setTimeout(saveOnIdle, 5000)
  }

  function input(change?: MarkdownInput) {
    const file = state.file
    if (!file) return false
    if (typeof change === 'object') {
      if (file.generation !== change.generation || file.editing || file.conflict) return false
      const { offset, checked } = change
      const { text } = file
      const marker = text.slice(offset - 1, offset + 2)
      if (!(checked ? /^\[\s\]$/ : /^\[[xX]\]$/).test(marker)) return false
      file.text = text.slice(0, offset) + (checked ? 'x' : ' ') + text.slice(offset + 1)
    } else {
      if (!file.editing || change === file.text) return false
      if (change !== undefined) file.text = change
    }

    edits++
    if (!file.dirty || file.failed) {
      file.dirty = true
      file.failed = false
      refresh()
    }
    if (!composing && !file.conflict) schedule()
    return true
  }

  function composition(active: boolean) {
    composing = active
    if (active) cancelTimers()
    else if (state.file?.dirty && !state.file.conflict) schedule()
  }

  function draft(file: MarkdownFile) {
    if (file.source || !file.editing) return file.text
    if (!editor.current) throw new Error('富文本编辑器尚未就绪，原文件已保留')
    return editor.current.snapshot()
  }

  async function persist(file: MarkdownFile) {
    const { path, revision } = file
    const direct = file.source || !file.editing
    const version = edits
    try {
      const text = await draft(file)
      // Lake also reports image dimensions and undo as changes. Do not touch
      // the file or trigger a filesystem notification on identical Markdown.
      if (direct || text !== file.text) {
        file.revision = await invoke<string>('save_markdown', {
          id: state.current!.id,
          path,
          revision,
          text,
        })
        // The source editor and reader may have changed file.text during IPC.
        if (!direct) file.text = text
        noteSaved({ folderId: state.current!.id, path })
        indexChanged(state.current!.id, [path])
      }
      file.dirty = edits !== version
      file.failed = false
    } catch (error) {
      cancelTimers()
      if (String(error).startsWith('MISSING:')) file.conflict = 'missing'
      else if (String(error).startsWith('CONFLICT:')) file.conflict = 'changed'
      else file.failed = true
      throw file.conflict ? new Error('磁盘上的文件已变化，草稿仍保留在栖墨中') : error
    } finally {
      refresh()
    }
  }

  function saveOnIdle() {
    cancelTimers()
    if (!composing && !state.file?.conflict) void flush(false).catch(notify)
  }

  async function flush(drain = true) {
    if (composing) {
      if (!drain) return
      // End a native composition before reading the final textarea value.
      if (document.activeElement instanceof HTMLTextAreaElement) document.activeElement.blur()
      await new Promise((resolve) => window.setTimeout(resolve, 0))
      if (composing) throw new Error('请先完成中文输入，再切换文档')
    }
    while (state.file) {
      if (writing) {
        await writing
        continue
      }
      const pending = editor.current?.pendingInput(drain)
      if (pending) {
        await pending
        continue
      }
      if (!state.file.dirty) return
      if (state.file.conflict) throw new Error('请先处理文件变更，未保存的草稿仍在当前页面')
      if (composing) {
        if (drain) throw new Error('请先完成中文输入，再切换文档')
        return
      }
      cancelTimers()
      writing = persist(state.file).finally(() => {
        writing = undefined
      })
      await writing
      if (!drain) return
    }
  }

  async function resolve(choice: Resolution) {
    const file = state.file
    if (!file || (!file.conflict && !file.failed)) return
    if (choice === 'copy') {
      const name = file.path.split('/').pop()!
      const text = await draft(file)
      if (!(await invoke<boolean>('save_markdown_copy', { name, text }))) return
      notify('草稿已另存为 Markdown 文件')
    }
    if (file !== state.file) return
    try {
      const source = await read(file.path)
      if (file === state.file) setFile(file.path, source, file)
    } catch (error) {
      // A file may now be inaccessible or have become binary. Once the draft
      // has been saved elsewhere or explicitly discarded it must not trap navigation.
      if (!String(error).startsWith('MISSING:')) notify(error)
      if (file === state.file) state.file = undefined
    }
  }

  return {
    state,
    init,
    select,
    open,
    clear() {
      cancelTimers()
      readNumber++
      state.file = undefined
    },
    flush,
    input,
    editor,
    composition,
    resolve,
    subscribe(handler: (paths: string[]) => void) {
      subscribers.add(handler)
      return () => {
        subscribers.delete(handler)
      }
    },
    dispose() {
      stopped = true
      readNumber++
      cleanup.forEach((stop) => stop())
      cancelTimers()
    },
  }
}

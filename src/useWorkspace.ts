import { useEffect, useState } from 'react'
import { createLinkedFile, type BatchResult } from './batch'
import { currentNote, requestedNote, noteKey, remapRecent, saveRecent, recentFiles, type Note, type NoteLocation, type NoteRef, type OpenMode } from './note'
import { capturePosition, restorePosition } from './readingPosition'
import { indexChanged, indexDocument } from './search'
import { createTabs, type CloseGroup, type Tab, type ViewMode } from './tabs'
import { externalStore } from './externalStore'
import { runExport, type ExportTask } from './exportTask'
import { Channel, invoke } from '@tauri-apps/api/core'
import type {
  Book,
  Doc,
  DocumentOutput,
  ExportFormat,
  ExportResult,
  HomeView,
  ImportProgress,
  ImportResult,
  ImportStatus,
  Move,
  Panel,
  ResourceLayout,
  Workspace,
} from './types'
import { clearBookIcons } from './components/BookIcon'
import { createDocumentSession } from './documentSession'
import { createFolderSession, type Resolution } from './folderSession'
import type { LocalFolder } from './folderTypes'
import { createUpdates } from './updates'

interface Question {
  label: string
  text?: string
  name?: string
  progress?: string
  danger?: boolean
  resolveDraft?: boolean
  action: (name: string) => Promise<void>
}

const importView = externalStore<ImportStatus>

interface WorkspaceState {
  workspace: Workspace
  panel?: Panel
  panelVersion: number
  question?: Question
  importStatus?: ReturnType<typeof importView>
  exportRequest?: {
    book: Book
    format: ExportFormat
    layout: ResourceLayout
    result?: ExportResult
    error?: string
  }
  exporting?: ExportTask
  importingFolder?: boolean
  blank: boolean
  home: boolean
  moving?: Doc
  homeView: HomeView
  loaded: boolean
  busy: boolean
  navigating: boolean
  progress: string
}

export function useWorkspace(notify: (message: unknown) => void) {
  const [actions] = useState(() => createWorkspace(notify))
  const view = actions.useView()
  // Subscribe to the view before even a synchronous local read can complete.
  useEffect(() => {
    void actions.start()
    const stopChecks = actions.updates.start()
    const stopNotes = requestedNote.subscribe(() => {
      const request = requestedNote.get()
      if (!request) return
      requestedNote.set(undefined)
      void actions.goTo(request.target, request.mode, request.locate)
    })
    const reload = (event: Event) => actions.reloadNote((event as CustomEvent<NoteRef>).detail)
    window.addEventListener('qimo-reload-note', reload)
    window.addEventListener('pagehide', actions.persistTabs)
    return () => {
      window.removeEventListener('pagehide', actions.persistTabs)
      window.removeEventListener('qimo-reload-note', reload)
      stopNotes()
      stopChecks?.()
      actions.dispose()
    }
  }, [actions])
  return { ...view, actions }
}

function createWorkspace(notify: (message: unknown) => void) {
  const session = createDocumentSession(notify, publish)
  const { doc: page, select, editor } = session
  const local = createFolderSession(notify, publish)
  const folders = local.state
  const flush = () => (folders.current ? local.flush() : session.flush())
  const ui: WorkspaceState = {
    workspace: { books: [], baseId: null, activeId: null, docs: [], ancestors: [] },
    panelVersion: 0,
    blank: false,
    home: false,
    homeView: { scrollTop: 0 },
    loaded: false,
    // The first render precedes the startup effect and must not expose an
    // interactive empty workspace or a transient "无法打开" message.
    busy: true,
    navigating: false,
    progress: '',
  }

  const tabs = createTabs()
  let disposition: OpenMode = 'current'
  let location: NoteLocation | undefined
  let cleanupPosition: (() => void) | undefined

  function shown(): Note | undefined {
    if (ui.blank || ui.home) return
    if (folders.current) {
      const path = folders.file?.path
      if (path) return fileNote(folders.current, path)
      return
    }
    if (page.active) return docNote(page.active)
  }

  function docNote(doc: Doc): Note {
    return { id: doc.id, title: doc === page.active ? page.title : doc.title,
      baseId: doc.baseId, subtitle: currentBook()?.name }
  }
  function fileNote(folder: LocalFolder, path: string): Note {
    return { folderId: folder.id, path, title: path.split('/').pop()!, subtitle: folder.name + '/' + path }
  }
  function mode(): ViewMode {
    const file = folders.file
    return file ? (!file.editing ? 'read' : file.source ? 'source' : 'edit') : page.reading ? 'read' : 'edit'
  }

  function remember() {
    const note = currentNote.get()
    if (!note) return
    const key = noteKey(note)
    // The active tab displays the live title. Keep the last value when it
    // moves to the background without serializing all tabs on each keystroke.
    if (page.active && note.id === page.active.id && note.title !== page.title)
      tabs.update(key, { note: { ...note, title: page.title } })
    const position = capturePosition()
    if (position) tabs.remember(key, position)
  }

  function syncTab() {
    const note = shown()
    const previous = currentNote.get()
    const key = note && noteKey(note)
    const switched = key !== (previous && noteKey(previous))
    const current = tabs.find()
    const destination = key ? tabs.find(key)?.destination : undefined
    const locate = location ?? destination
    location = undefined
    if (note) {
      if (current?.key !== key || current?.mode !== mode() || current?.note?.title !== note.title ||
          disposition === 'new' || destination || current?.note?.subtitle !== note.subtitle)
        tabs.open(note, disposition, mode())
      if (switched || note.title !== previous?.title || note.subtitle !== previous?.subtitle)
        currentNote.set(note)
      if (switched && note.folderId !== undefined)
        saveRecent([{ ...note, lastOpenedAt: Date.now() }, ...recentFiles.get().filter((item) => noteKey(item) !== key)])
    } else {
      if (!ui.blank) tabs.deactivate()
      currentNote.set(undefined)
    }
    disposition = 'current'
    if (switched || locate) {
      cleanupPosition?.()
      const position = tabs.find()?.position
      if (locate?.heading && note?.id) {
        cleanupPosition = undefined
        return locate.heading
      }
      cleanupPosition = note && (locate || position) ? restorePosition(position, locate) : undefined
    }
  }

  async function resume(view?: ViewMode) {
    if (!view) return
    if (folders.file) {
      folders.file.editing = view !== 'read'
      folders.file.source = view === 'source'
    } else if (view === 'edit') await session.edit()
    else if (page.published) await session.preview()
  }

  async function navigate(target: NoteRef, view?: ViewMode, reload = false, heading?: string) {
    if (target.id !== undefined) {
      await load(null, target.id, false, undefined, reload)
    } else {
      const folder = folders.roots.find((item) => item.id === target.folderId)
      if (!folder) throw new Error('文件夹已移除，请重新打开')
      await local.open(target.path, folder, reload, heading)
      await select(undefined)
      ui.home = false
      ui.blank = false
    }
    await resume(view)
    ui.panel = undefined
  }

  async function goTo(target: NoteRef, open: OpenMode = 'current', locate?: NoteLocation) {
    if (open === 'background') {
      const title = 'title' in target ? String(target.title) : target.path?.split('/').pop() || '文档'
      const subtitle = 'subtitle' in target && typeof target.subtitle === 'string' ? target.subtitle : undefined
      const baseId = 'baseId' in target && typeof target.baseId === 'number' ? target.baseId : undefined
      const view = locate?.draft === undefined ? undefined : locate.draft ? 'edit' : 'read'
      tabs.open(target.id !== undefined ? { id: target.id, baseId, title, subtitle } :
        { folderId: target.folderId, path: target.path, title, subtitle }, open, view, locate)
      return
    }
    if (pending) await pending
    return run(async () => {
      const key = noteKey(target)
      const preferred = locate?.draft ? 'edit' : locate?.draft === false ? 'read' : tabs.find(key)?.mode
      if (currentNote.get() && key === noteKey(currentNote.get()!)) {
        await resume(preferred)
        ui.panel = undefined
      } else await navigate(target, preferred, false, locate?.heading)
      location = locate
      disposition = open
    })
  }

  async function clearPage() {
    await select(undefined)
    local.clear()
    ui.blank = true
    ui.home = false
  }
  async function display(tab?: Tab) {
    if (!tab?.note) await clearPage()
    else await navigate(tab.note, tab.mode, false, tab.destination?.heading)
  }
  function activate(tab: Tab) {
    if (tab.key === tabs.state.get().active) return
    return run(async () => {
      await display(tab)
      tabs.add(tab)
    })
  }
  function closeTabs(key: string, group: CloseGroup = 'one') {
    const close = tabs.closing(key, group)
    if (!close.switching) return close.commit()
    return run(async () => {
      if (close.next) await display(close.next)
      else await clearPage()
      close.commit()
    })
  }
  function tabCommand(command: string) {
    const { items, active } = tabs.state.get()
    if (command === 'new-tab') return run(async () => {
      await clearPage()
      tabs.blank()
    })
    if (command === 'close-tab') return active && closeTabs(active)
    if (command === 'restore-tab') {
      const tab = tabs.closed[0]
      if (!tab) return notify('没有可重新打开的标签页')
      return run(async () => {
        await display(tab)
        tabs.closed.shift()
        tabs.add(tab)
      })
    }
    if (!items.length) return
    const start = items.findIndex((item) => item.key === active)
    activate(items[(start + (command === 'next-tab' ? 1 : -1) + items.length) % items.length])
  }

  async function createLinked(title: string, source: NoteRef): Promise<NoteRef> {
    if (source.id === undefined) return createLinkedFile(source, title)
    const baseId = page.active?.baseId
    if (!baseId || page.active?.id !== source.id) throw new Error('请在原文档中新建链接')
    const id = await invoke<number>('create_document', { baseId, parentId: null, title })
    indexDocument(id)
    if (page.active?.id === source.id) {
      ui.workspace = await invoke<Workspace>('load_workspace', { baseId, focusId: source.id })
      ui.homeView.overview = undefined
      publish()
    }
    return { id }
  }

  function reloadNote(target: NoteRef) {
    const active = currentNote.get()
    if (active && noteKey(active) === noteKey(target))
      return run(() => navigate(target, target.id !== undefined ? 'edit' : mode(), true))
  }

  async function afterBatch(result: BatchResult) {
    const { changes } = result
    const before = currentNote.get()
    const active = before && changes.find((c) => c.from && noteKey(c.from) === noteKey(before))
    tabs.remap(changes)
    remapRecent(changes)
    window.dispatchEvent(new CustomEvent('qimo-batch-changed', { detail: result }))
    if (pending) await pending
    return run(async () => {
      if (result.action === 'newFile' && changes[0]?.to) {
        await navigate(changes[0].to, 'edit')
        disposition = 'new'
      } else if (active?.to) {
        const draft = result.action === 'replace' && active.to.id !== undefined
        await navigate(active.to, draft ? 'edit' : mode(), true)
      }
      else if (active) {
        if (folders.current) local.clear()
        else await load(ui.workspace.baseId, null, true)
      } else if (!folders.current && !ui.blank) {
        await load(ui.workspace.baseId, page.active?.id, ui.home)
      }
    })
  }

  function persistTabs() {
    remember()
    tabs.persist()
  }

  function currentBook() {
    return ui.workspace.books.find((item) => item.id === ui.workspace.baseId)
  }

  // Publish one consistent view of the directory and editor when a command
  // completes. Large note bodies and paginated tree data stay shared.
  const view = externalStore(snapshot())
  function snapshot() {
    return { ...ui, ...page, book: currentBook(), folders: { ...folders } }
  }
  function publish() {
    // Reuse totals when navigating unchanged notes in the same directory.
    if (page.state === 'dirty') ui.homeView.overview = undefined
    view.set(snapshot())
  }

  let requested: Doc | undefined
  let pending: Promise<void> | undefined
  let focusTitle = false
  let closed = false
  const updates = createUpdates(
    () => ui.panel === 'settings' && !ui.busy && !ui.question && !pending && !closed,
    // Reserve the transfer slot throughout download. Drain edits after verification.
    (job) => run(job, null, true),
    async () => {
      await session.finishVisits()
      await flush()
      if (folders.file?.conflict) throw new Error('请先处理本地文件变更，再更新栖墨')
    },
    notify,
  )

  // Navigation, structural edits and transfers share a single save barrier.
  function run(action: () => void | Promise<void>, message: string | null = '', resolvingDraft = false) {
    if (pending || closed) return
    remember()
    const previous = editor.current
    const previousId = page.active?.id
    // On a clean navigation, queue the IPC read before React paints the busy
    // controls. Both paths still drain drafts and IME input before the action.
    const ready = resolvingDraft
      ? Promise.resolve()
      : ui.navigating
        ? flush()
        : session.finishVisits().then(flush)
    const timer = message === null ? undefined : window.setTimeout(() => {
      if (!ui.progress && !ui.importStatus && !ui.exportRequest) setProgress(message || '正在处理…')
    }, 450)
    pending = ready
      .then(action)
      .finally(() => {
        window.clearTimeout(timer)
        pending = undefined
        if (closed) return
        ui.busy = false
        ui.progress = ''
        ui.navigating = false
        const heading = syncTab()
        // Commit the new layer before asking Lake to move the selection.
        window.ReactDOM.flushSync(publish)
        if (ui.importStatus || ui.exportRequest || ui.home) return
        // Focusing the first paragraph would undo a jump in a virtualized editor.
        if (heading) {
          editor.current?.jumpToAnchor(heading)
        } else if (focusTitle) {
          focusTitle = false
          editor.current?.focusTitle()
        } else if (
          (previous !== editor.current || previousId !== page.active?.id) &&
          !page.reading
        ) {
          editor.current?.focusBody()
        }
      })
      .catch(notify)
    if (!ui.busy) {
      ui.busy = true
      publish()
    }
    return pending
  }

  function setProgress(message: string) {
    if (!ui.busy) return
    ui.progress = message
    publish()
  }

  async function close(destroy: () => Promise<void>) {
    if (updates.interceptClose()) return
    if (pending) await pending
    await run(async () => {
      // WKWebView can still be committing the last title/save paint during
      // native teardown. Allow it to finish, even when the window is hidden
      // and animation callbacks are throttled. Never repaint after destroy.
      if (!document.hidden) {
        await new Promise<void>((resolve) => {
          const fallback = window.setTimeout(resolve, 100)
          requestAnimationFrame(() =>
            requestAnimationFrame(() => {
              window.clearTimeout(fallback)
              resolve()
            }),
          )
        })
      }
      persistTabs()
      await destroy()
      closed = true
    }, '正在保存并退出…')
  }

  async function load(
    baseId: number | null = null,
    focusId: number | null = null,
    home = false,
    startup?: Promise<LocalFolder | undefined>,
    reload = false,
  ) {
    const data = await invoke<Workspace>('load_workspace', { baseId, focusId })
    const folder = (await startup) ?? (!data.books.length ? folders.roots[0] : undefined)
    // A missing link target otherwise falls back to an unrelated recent document.
    if (baseId === null && focusId !== null && data.activeId !== focusId)
      throw new Error('链接指向的文档不存在或已移入回收站')
    // IPC serializes the ancestor path and the directory independently. Edit
    // the actual row so a renamed child stays current after switching away.
    const doc =
      data.docs.find((item) => item.id === data.activeId) ??
      data.initialChildren?.find((item) => item.id === data.activeId) ??
      data.ancestors.at(-1)
    // A visit to the library overview must not read a note body or mark it as visited.
    await select(home || folder ? undefined : doc, undefined, ui.home || !!ui.panel, reload)
    if (folders.current || folder) await local.select(folder)
    ui.blank = false
    ui.home = home
    ui.homeView = { scrollTop: 0 }
    ui.workspace = data
    ui.loaded = true
  }

  function openHome(id: number) {
    if (folders.current || id !== ui.workspace.baseId) return run(() => load(id, null, true))
    if (!ui.home) {
      return run(() => {
        ui.blank = false
        ui.home = true
      })
    }
  }

  async function setBookIcon(baseId: number, png: string | null) {
    await invoke('set_book_icon', { baseId, png })
    ui.workspace = {
      ...ui.workspace,
      books: ui.workspace.books.map((book) =>
        book.id === baseId
          ? { ...book, hasIcon: !!png, iconVersion: (book.iconVersion ?? 0) + 1 }
          : book,
      ),
    }
    publish()
  }

  function start() {
    return run(async () => {
      const startup = local.init(openFromFinder).catch((error) => {
        notify(error)
        return undefined
      })
      const saved = tabs.find()
      if (!saved) return load(null, null, false, startup)
      const folder = await startup
      if (folder && folder.id !== saved.note?.folderId) return load(null, null, false, startup)
      try {
        if (saved.note?.id !== undefined) await navigate(saved.note, saved.mode)
        else {
          await load(null, null, true, startup)
          await display(saved)
        }
      } catch (error) {
        notify(error)
        tabs.remap([], (note) => noteKey(note) === saved.key)
        await load(null, null, false, startup)
      }
    }, '正在打开工作区…')
  }

  async function showFolder(folder: LocalFolder) {
    updates.leaveSettings()
    if (!folders.roots.some((item) => item.id === folder.id))
      folders.roots = [...folders.roots, folder]
    if (folders.current?.id !== folder.id) {
      await select(undefined)
      await local.select(folder)
    }
    ui.blank = false
    ui.home = false
    ui.panel = undefined
  }

  async function openFromFinder(folder: LocalFolder) {
    // A drop can arrive during startup or a long-running import.
    const roots = await invoke<LocalFolder[]>('list_folders').catch(() => folders.roots)
    while (pending) await pending
    if (closed) return
    folders.roots = roots
    publish()
    run(() => showFolder(folder))
  }

  function pickFolder() {
    run(async () => {
      const folder = await invoke<LocalFolder | null>('pick_folder')
      if (folder) await showFolder(folder)
    }, '请选择要打开的文件夹')
  }

  function removeFolder(folder: LocalFolder) {
    ui.question = {
      label: '移除文件夹',
      text: '从栖墨的文件夹列表中移除「' + folder.name + '」？磁盘上的文件会全部保留。',
      danger: true,
      async action() {
        await invoke('remove_folder', { id: folder.id })
        tabs.remap([], (note) => note.folderId === folder.id)
        saveRecent(recentFiles.get().filter((note) => note.folderId !== folder.id))
        folders.roots = folders.roots.filter((item) => item.id !== folder.id)
        if (folders.current?.id !== folder.id) return
        await local.select(folders.roots[0])
        ui.home = !folders.current && !!currentBook()
      },
    }
    publish()
  }

  function resolveDraft(choice: Resolution) {
    const file = folders.file
    if (!file) return
    if (choice === 'copy' || !file.dirty) return run(() => local.resolve(choice), '', true)
    ui.question = {
      label: '放弃草稿',
      text: '确定放弃当前未保存的修改？栖墨会重新读取磁盘上的文件。',
      danger: true,
      resolveDraft: true,
      action: () => local.resolve(choice),
    }
    publish()
  }

  function openPanel(name: Panel) {
    run(() => {
      if (name === 'settings') updates.openSettings()
      ui.panel = name
    })
  }

  async function showResult(doc: Doc) {
    await load(doc.baseId, doc.id)
    ui.panel = undefined
  }

  // Preserve the latest click while a prior read is in flight. An abandoned
  // result must not create an editor or enter the recently opened list.
  async function openDocument(doc: Doc, open: OpenMode = 'current') {
    if (open === 'background') return tabs.open(docNote(doc), open)
    if (open === 'new' && !ui.home && doc.id === page.active?.id) {
      tabs.open(docNote(doc), open, mode())
      return
    }
    if (ui.navigating) {
      disposition = open
      requested = doc
      return
    }
    if (pending) return
    if (!ui.home && doc.id === page.active?.id) {
      if (!page.reading) editor.current?.focusBody()
      return
    }
    disposition = open
    ui.navigating = true
    requested = doc
    await run(async () => {
      while (requested) {
        const next = requested
        requested = undefined
        try {
          await select(next, () => !!requested, ui.home)
          if (!requested) {
            ui.home = false
            ui.blank = false
            if (disposition !== 'current' || tabs.find('d:' + next.id)?.key !== tabs.state.get().active)
              await resume(tabs.find('d:' + next.id)?.mode)
          }
        } catch (error) {
          if (!requested) throw error
        }
      }
    })
  }

  async function addDocument(baseId: number, parentId: number | null) {
    const id = await invoke<number>('create_document', { baseId, parentId })
    await load(baseId, id)
    focusTitle = true
  }

  function createDoc(parentId: number | null) {
    const baseId = ui.workspace.baseId
    if (baseId !== null) run(() => addDocument(baseId, parentId))
    else createBook()
  }

  async function createBookWithDocument(name: string) {
    const id = await invoke<number>('create_book', { name })
    try {
      await addDocument(id, null)
    } catch (error) {
      await load(id)
      throw error
    }
  }

  function createBook() {
    ui.question = { label: '新建知识库', name: '', action: createBookWithDocument }
    publish()
  }

  function renameBook(target: Book) {
    ui.question = {
      label: '重命名知识库',
      name: target.name,
      async action(name) {
        await invoke('rename_book', { id: target.id, name })
        ui.workspace = {
          ...ui.workspace,
          books: ui.workspace.books.map((book) =>
            book.id === target.id ? { ...book, name } : book,
          ),
        }
      },
    }
    publish()
  }

  function moveBook(id: number, position: number) {
    run(async () => {
      await invoke('move_book', { id, position })
      const books = ui.workspace.books.slice()
      const index = books.findIndex((item) => item.id === id)
      if (index >= 0) books.splice(position, 0, ...books.splice(index, 1))
      ui.workspace = { ...ui.workspace, books }
    })
  }

  function undoMedia() {
    const keep = editor.current?.undoMedia()
    return keep?.length ? { keep } : {}
  }

  function deleteBook(target: Book) {
    ui.question = {
      label: '删除知识库',
      text: `确认删除知识库「${target.name}」？该库的全部文档、草稿、回收站内容、图片和附件将被永久删除，无法恢复。其他知识库仍在使用的图片和附件会保留。`,
      danger: true,
      progress: '正在删除知识库…',
      async action() {
        await invoke('delete_book', { id: target.id, ...undoMedia() })
        tabs.remap([], (note) => note.baseId === target.id)
        indexChanged()
        const books = ui.workspace.books.filter((book) => book.id !== target.id)
        if (target.id !== ui.workspace.baseId) {
          ui.workspace = { ...ui.workspace, books }
          return
        }
        // Drop the deleted editor even if loading the next book fails. A local
        // folder can be in the foreground while the previous book is selected.
        session.reset()
        ui.workspace = { books, baseId: null, activeId: null, docs: [], ancestors: [] }
        ui.home = false
        ui.homeView = { scrollTop: 0 }
        if (!folders.current) await load()
      },
    }
    publish()
  }

  function currentTitle(doc: Doc) {
    return page.active?.id === doc.id ? page.active.title : doc.title
  }

  function renameDoc(doc: Doc) {
    ui.question = {
      label: '重命名文档',
      name: currentTitle(doc),
      async action(title) {
        await invoke('rename_document', { id: doc.id, title })
        tabs.remap([{ from: { id: doc.id }, to: { id: doc.id }, title }])
        indexDocument(doc.id)
        doc.title = title
        doc.updatedAt = Date.now()
        ui.homeView = { scrollTop: ui.homeView.scrollTop }
        ui.workspace = { ...ui.workspace }
        if (page.active?.id === doc.id) {
          page.active.title = title
          page.draftTitle = undefined
        }
      },
    }
    publish()
  }

  function duplicateDoc(id: number) {
    return run(async () => {
      const copy = await invoke<number>('duplicate_document', { id })
      await load(ui.workspace.baseId, copy)
    }, '正在复制文档…')
  }

  function relocateDoc(baseId: number, parentId: number | null) {
    const source = ui.moving
    if (!source) return
    return run(async () => {
      await invoke('relocate_document', { id: source.id, baseId, parentId })
      ui.moving = undefined
      await load(baseId, source.id)
    }, '正在移动文档…')
  }

  function exportDoc(id: number, format: DocumentOutput) {
    const printing = format === 'print'
    return run(async () => {
      try {
        const name = page.active?.title || '未命名文档'
        const done = await runExport<boolean>(name, { id, format }, showExport)
        if (done && !printing) notify('文档已导出')
        else if (ui.exporting) notify('导出已取消')
      } finally {
        ui.exporting = undefined
      }
    }, printing ? '正在准备打印…' : null)
  }

  function moveDoc(move: Move) {
    run(async () => {
      await invoke('move_document', { ...move })
      await load(ui.workspace.baseId, page.active?.id, ui.home)
    })
  }

  function removeDoc(doc: Doc, permanent = false) {
    run(async () => {
      const id = doc.id
      const size = await invoke<number>('branch_size', { id })
      const label = permanent ? '彻底删除' : '移入回收站'
      const title = currentTitle(doc) || '未命名文档'
      const children = size > 1 ? `及其 ${size - 1} 篇子文档` : ''
      const warning = permanent ? '将被永久删除，无法撤销。' : '将被移入回收站。'
      ui.question = {
        label,
        text: `「${title}」${children}${warning}`,
        danger: true,
        async action() {
          if (permanent) await invoke('purge_document', { id, ...undoMedia() })
          else await invoke('trash_document', { id })
          tabs.remap([], (note) => note.id === id)
          indexChanged()
          if (permanent) ui.panelVersion++
          else await load(ui.workspace.baseId, page.active?.id, ui.home)
        },
      }
    })
  }

  function restore(doc: Doc) {
    run(async () => {
      const atRoot = await invoke<boolean>('restore_document', { id: doc.id })
      indexChanged()
      await showResult(doc)
      notify(atRoot ? '原父文档不可用，已恢复到知识库根目录' : '已恢复到原位置')
    })
  }

  function cleanupMedia() {
    ui.question = {
      label: '清理未引用资源',
      text: '永久删除所有知识库中已无文档引用的图片和附件？正文、草稿、回收站和当前编辑器撤销记录使用的资源会保留。此操作无法撤销。',
      danger: true,
      progress: '正在核对图片和附件引用…',
      async action() {
        const count = await invoke<number>('cleanup_unused_media', undoMedia())
        notify(count ? `已清理 ${count} 个未引用资源` : '没有需要清理的资源')
      },
    }
    publish()
  }

  function backup() {
    run(async () => {
      if (await invoke<boolean>('backup_database')) notify('备份已保存')
    }, '正在备份全部知识库和图片…')
  }

  async function openImported(result: ImportResult) {
    // The import is already committed. A read failure should only retry opening it.
    try {
      await load(result.baseId, result.focusId || null)
      ui.importStatus = importView({ ...result, openError: undefined })
    } catch (error) {
      ui.importStatus = importView({ ...result, openError: String(error) })
    }
  }

  function importBook(folder?: LocalFolder | null) {
    run(async () => {
      ui.importingFolder = folder !== undefined
      const onProgress = new Channel<ImportProgress>((value) => {
        // Mount once, then update only the dialog while the workspace stays inert.
        if (ui.importStatus) return ui.importStatus.set(value)
        ui.importStatus = importView(value)
        publish()
      })
      let result: ImportResult | null
      try {
        result = await invoke<ImportResult | null>(
          ui.importingFolder ? 'import_folder' : 'import_lakebook',
          { onProgress, id: folder?.id ?? null },
        )
      } catch (error) {
        ui.importStatus = importView({ error: error instanceof Error ? error.message : String(error) })
        return
      } finally {
        // A queued progress event must never replace the final report.
        onProgress.onmessage = () => {}
      }
      if (result?.baseId != null) {
        indexChanged()
        await openImported(result)
      } else {
        ui.importStatus = result ? importView(result) : undefined
      }
    }, folder ? '正在转换文件夹…' : folder === null ? '请选择要导入的文件夹' : '请选择语雀 Lakebook 文件')
  }

  function exportBook(book: Book, format: ExportFormat) {
    run(() => {
      ui.exportRequest = { book, format, layout: 'shared' }
    })
  }

  function showExport(task: ExportTask) {
    ui.exporting = task
    publish()
  }

  function startExport(layout: ResourceLayout) {
    const request = ui.exportRequest
    if (!request) return
    const { book, format } = request
    run(async () => {
      ui.exportRequest = { book, format, layout }
      try {
        const options = { id: book.id, format, layout }
        const result = await runExport<ExportResult | null>(book.name, options, showExport)
        if (result) {
          ui.exportRequest = { book, format, layout, result }
        } else if (ui.exporting) {
          // Dismissing the picker keeps the form. Cancelling a running job closes it.
          ui.exportRequest = undefined
          notify('导出已取消')
        }
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error)
        ui.exportRequest = { book, format, layout, error: message }
      } finally {
        ui.exporting = undefined
      }
    })
  }

  function closeTransfer() {
    if (ui.exporting) return ui.exporting.toggleConfirmation()
    if (ui.busy) return
    ui.importStatus = undefined
    ui.exportRequest = undefined
    window.ReactDOM.flushSync(publish)
    if (!page.reading) editor.current?.focusBody()
  }

  function recover() {
    ui.question = {
      label: '从备份恢复',
      danger: true,
      progress: '正在校验并恢复备份…',
      text: '所选备份会替换全部知识库、文档和图片。恢复前会先校验备份，并为当前数据生成安全副本。',
      async action() {
        if (!(await invoke<boolean>('restore_database'))) return
        ui.panel = undefined
        ui.loaded = false
        // Restored primary keys may coincide with those of the old database.
        clearBookIcons()
        tabs.remap([], (note) => note.id !== undefined)
        indexChanged()
        session.reset()
        window.ReactDOM.flushSync(publish)
        await load()
        notify('已恢复全部知识库')
      },
    }
    publish()
  }

  function confirmAction(name: string) {
    const prompt = ui.question
    if (!prompt) return
    ui.question = undefined
    run(() => prompt.action(name), prompt.progress, prompt.resolveDraft)
  }

  return {
    useView: view.useValue,
    tabs,
    tabCommand,
    closeTabs,
    activate,
    persistTabs,
    createLinked,
    afterBatch,
    goTo,
    reloadNote,
    findText() {
      cleanupPosition?.()
      cleanupPosition = restorePosition(undefined, { query: '' })
    },
    updates,
    setProgress,
    closePanel() {
      ui.panel = undefined
      publish()
    },
    cancelAction() {
      ui.question = undefined
      publish()
    },
    editor,
    flush,
    changed: session.changed,
    tasksSaved(id: number) {
      session.tasksSaved(id)
      ui.homeView.overview = undefined
    },
    editTitle: session.editTitle,
    dispose() {
      cleanupPosition?.()
      session.dispose()
      local.dispose()
    },
    pickFolder,
    selectFolder: (folder: LocalFolder) => run(() => showFolder(folder)),
    removeFolder,
    openFile(path: string, open: OpenMode = 'current') {
      if (folders.current) return goTo(fileNote(folders.current, path), open)
    },
    openMarkdownLink(path: string, anchor?: string) {
      if (folders.current) return goTo(fileNote(folders.current, path), 'current', anchor ? { heading: anchor } : undefined)
    },
    subscribeFolder: local.subscribe,
    editMarkdown: local.input,
    composeMarkdown: local.composition,
    markdownEditor: local.editor,
    toggleSource: () =>
      run(() => {
        if (folders.file) folders.file.source = !folders.file.source
      }),
    resolveDraft,
    openDocument,
    openHome,
    setBookIcon,
    start,
    close,
    openPanel,
    openResult: (doc: Doc) => run(() => showResult(doc)),
    addBook: (name: string) => run(() => createBookWithDocument(name)),
    switchBook: (id: number) => run(() => load(id)),
    toggleReading: () =>
      run(() => {
        if (!folders.file) return page.reading ? session.edit() : session.preview()
        folders.file.editing = !folders.file.editing
        folders.file.source = false
      }),
    publishDoc: () =>
      run(async () => {
        await session.publishDocument()
        ui.homeView.overview = undefined
      }, page.published ? '正在更新文档…' : '正在发布文档…'),
    duplicateDoc,
    setMoving(doc?: Doc) {
      ui.moving = doc
      publish()
    },
    relocateDoc,
    exportDoc,
    createBook,
    renameBook,
    moveBook,
    deleteBook,
    createDoc,
    renameDoc,
    moveDoc,
    removeDoc,
    restore,
    backup,
    cleanupMedia,
    importLakebook: () => importBook(),
    importFolder: (folder?: LocalFolder) => importBook(folder ?? null),
    exportBook,
    startExport,
    closeTransfer,
    retryOpen: (result: ImportResult) => run(() => openImported(result)),
    recover,
    confirmAction,
  }
}

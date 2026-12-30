import { useEffect, useState } from 'react'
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
import { requestedDocumentId } from './pageLinks'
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
    const stop = requestedDocumentId.subscribe(() => {
      const id = requestedDocumentId.get()
      if (id === null) return
      requestedDocumentId.set(null)
      actions.openLinkedDocument(id)
    })
    return () => {
      stop()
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
    home: false,
    homeView: { scrollTop: 0 },
    loaded: false,
    // The first render precedes the startup effect and must not expose an
    // interactive empty workspace or a transient "无法打开" message.
    busy: true,
    navigating: false,
    progress: '',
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
        // Commit the new layer before asking Lake to move the selection.
        window.ReactDOM.flushSync(publish)
        if (ui.importStatus || ui.exportRequest || ui.home) return
        if (focusTitle) {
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
      await destroy()
      closed = true
    }, '正在保存并退出…')
  }

  async function load(
    baseId: number | null = null,
    focusId: number | null = null,
    home = false,
    startup?: Promise<LocalFolder | undefined>,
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
    await select(home || folder ? undefined : doc, undefined, ui.home || !!ui.panel)
    if (folders.current || folder) await local.select(folder)
    ui.home = home
    ui.homeView = { scrollTop: 0 }
    ui.workspace = data
    ui.loaded = true
  }

  function openHome(id: number) {
    if (folders.current || id !== ui.workspace.baseId) return run(() => load(id, null, true))
    if (!ui.home) {
      return run(() => {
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
    return run(() => {
      const startup = local.init(openFromFinder).catch((error) => {
        notify(error)
        return undefined
      })
      return load(null, null, false, startup)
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
  async function openDocument(doc: Doc) {
    if (ui.navigating) {
      requested = doc
      return
    }
    if (pending || (!ui.home && doc.id === page.active?.id)) return
    ui.navigating = true
    requested = doc
    await run(async () => {
      while (requested) {
        const next = requested
        requested = undefined
        try {
          await select(next, () => !!requested, ui.home)
          if (!requested) ui.home = false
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

  function deleteBook(target: Book) {
    if (target.hasDocuments) return
    ui.question = {
      label: '删除知识库',
      text: '确认删除知识库「' + target.name + '」？若回收站中仍有该库的文档，将无法删除。',
      danger: true,
      async action() {
        await invoke('delete_book', { id: target.id })
        if (target.id === ui.workspace.baseId) {
          await load()
          return
        }
        ui.workspace = {
          ...ui.workspace,
          books: ui.workspace.books.filter((book) => book.id !== target.id),
        }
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
          await invoke(permanent ? 'purge_document' : 'trash_document', { id })
          if (permanent) ui.panelVersion++
          else await load(ui.workspace.baseId, page.active?.id, ui.home)
        },
      }
    })
  }

  function restore(doc: Doc) {
    run(async () => {
      const atRoot = await invoke<boolean>('restore_document', { id: doc.id })
      await showResult(doc)
      notify(atRoot ? '原父文档不可用，已恢复到知识库根目录' : '已恢复到原位置')
    })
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
      if (result) await openImported(result)
      else ui.importStatus = undefined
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
    editTitle: session.editTitle,
    dispose() {
      session.dispose()
      local.dispose()
    },
    pickFolder,
    selectFolder: (folder: LocalFolder) => run(() => showFolder(folder)),
    removeFolder,
    openFile: (path: string) => run(() => local.open(path)),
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
    openLinkedDocument: (id: number) => run(() => load(null, id)),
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

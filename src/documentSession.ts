import { createRef } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { noteSaved } from './note'
import { indexDocument } from './search'
import type DocumentStage from './components/DocumentStage'
import type { Body, Doc } from './types'

const emptyBody: Body = { content: '', tag: null }

type SaveState = 'clean' | 'dirty' | 'failed'
interface DocumentContent {
  content: string | null
  tag: string | null
  published: boolean
  hasDraft: boolean
  title: string
}

const labels = { clean: '草稿已保存', dirty: '草稿保存中…', failed: '保存失败，重试' }

// Keep the revision and the in-flight write outside React's render cycle. Lake
// can report edits between any two awaits, including while another note loads.
export function createDocumentSession(notify: (message: unknown) => void, refresh: () => void) {
  const editor = createRef<DocumentStage>()
  const doc = {
    active: undefined as Doc | undefined,
    body: emptyBody,
    reading: false,
    published: false,
    hasDraft: false,
    draftTitle: undefined as string | undefined,
    get title() {
      return this.draftTitle ?? this.active?.title ?? ''
    },
    editorGroup: 0,
    state: 'clean' as SaveState,
    get status() {
      if (this.state === 'clean' && this.published && !this.hasDraft) return '已保存'
      return labels[this.state]
    },
  }
  let visits = Promise.resolve()
  let revision = 0
  let writing: Promise<void> | undefined
  let debounce = 0
  let deadline = 0
  let tasksUpdated = false

  function cancelTimers() {
    window.clearTimeout(debounce)
    window.clearTimeout(deadline)
    deadline = 0
  }

  function changed(titleChanged = false) {
    if (doc.reading || !doc.active) return
    const first = doc.state !== 'dirty'
    doc.state = 'dirty'
    if (first || titleChanged) refresh()
    revision++
    window.clearTimeout(debounce)
    debounce = window.setTimeout(saveOnIdle, 800)
    // Constant typing must not postpone the first write indefinitely.
    if (!deadline) deadline = window.setTimeout(saveOnIdle, 5000)
  }

  function saveOnIdle() {
    cancelTimers()
    save(false).catch(notify)
  }

  async function persist() {
    const current = doc.active
    const page = editor.current
    if (!current || !page || doc.reading) throw new Error('编辑器尚未就绪，修改仍保留在当前页面')
    const pending = revision
    const title = doc.title.trim() || '未命名文档'
    const { content: lake, plainText } = await page.snapshot()
    const tag = await invoke<string | null>('save_document', {
      id: current.id,
      title,
      content: lake,
      plainText,
    })
    indexDocument(current.id)
    noteSaved({ id: current.id })
    // Never publish an older snapshot over edits made during the asynchronous write.
    if (revision === pending) {
      if (!doc.published) current.updatedAt = Date.now()
      doc.hasDraft = true
      doc.body = { content: lake, tag }
      doc.state = 'clean'
      refresh()
    }
  }

  async function save(drain: boolean) {
    for (;;) {
      if (writing) {
        await writing
        // Newer keystrokes already scheduled their own background save.
        if (!drain && deadline) return
        continue
      }
      const input = editor.current?.pendingInput(drain)
      if (input) {
        await input
        continue
      }
      if (doc.state === 'clean') return

      cancelTimers()
      writing = persist()
        .catch((error) => {
          cancelTimers()
          doc.state = 'failed'
          refresh()
          throw error
        })
        .finally(() => {
          writing = undefined
        })
      await writing
      // Only explicit saves, navigation and closing must wait for every last edit.
      if (!drain) return
    }
  }

  function flush() {
    return save(true)
  }

  async function loadBody(id: number, draft = false) {
    const cached = editor.current?.cachedBody(id)
    const { content, tag, published, hasDraft, title } = await invoke<DocumentContent>(
      'load_document',
      { id, known: cached?.tag, draft },
    )
    const body = content !== null ? { content, tag } : cached
    if (!body || (content === null && (!tag || body.tag !== tag)))
      throw new Error('文档读取失败，请重试')
    return { body, published, hasDraft, title }
  }

  function tasksSaved(id: number) {
    if (!doc.reading || doc.active?.id !== id) return
    // The viewer already reflects the checkmarks. Keep the original content
    // paired with its cache tag and fetch the new body only on entering edit.
    tasksUpdated = true
    doc.active.updatedAt = Date.now()
    indexDocument(id)
    noteSaved({ id })
  }

  async function edit() {
    if (!doc.active || !doc.reading) return
    if (doc.hasDraft || tasksUpdated) {
      const draft = await loadBody(doc.active.id, true)
      doc.draftTitle = draft.title
      doc.body = draft.body
      tasksUpdated = false
    }
    doc.reading = false
  }

  async function preview() {
    if (!doc.active || doc.reading) return
    if (!doc.published) return notify('首次发布后即可预览')
    if (doc.hasDraft) {
      const published = await loadBody(doc.active.id)
      if (doc.state !== 'clean') return
      doc.active.title = published.title
      doc.body = published.body
    }
    doc.draftTitle = undefined
    doc.reading = true
  }

  // run() drains the editor before committing. Rust promotes the saved draft in
  // one transaction, so the Lake body never needs a second trip over IPC.
  async function publishDocument() {
    const current = doc.active
    if (!current || doc.reading) return
    if (doc.published && !doc.hasDraft) return preview()
    const pending = revision
    const title = doc.title.trim() || '未命名文档'
    await invoke('publish_document', { id: current.id })
    indexDocument(current.id)
    noteSaved({ id: current.id })
    // A late input while publishing the first draft still owns its editable title.
    if (revision !== pending && !doc.published) doc.draftTitle = current.title
    current.title = title
    current.updatedAt = Date.now()
    doc.published = true
    doc.hasDraft = revision !== pending
    if (doc.hasDraft) {
      notify('已发布，后续修改将保存为草稿')
      return
    }
    doc.draftTitle = undefined
    doc.reading = true
  }

  // The caller flushes before selecting another document.
  async function select(next: Doc | undefined, superseded = () => false, reopen = false, reload = false) {
    if (!reload && doc.active && next?.id === doc.active.id) {
      doc.active = next
      if (reopen && doc.published) await preview()
      return
    }
    const data = next ? await loadBody(next.id) : undefined
    if (superseded()) return
    // A pending IME commit or Lake image completion may arrive during the read.
    // Keep the outgoing editor alive until that final revision is durable.
    if (doc.state !== 'clean' || writing || editor.current?.pendingInput()) await flush()
    if (superseded()) return
    if (reload || (editor.current && !editor.current.reusable())) doc.editorGroup++
    doc.body = data?.body ?? emptyBody
    tasksUpdated = false
    doc.active = next
    if (next && data?.title !== undefined) next.title = data.title
    doc.published = data?.published ?? false
    doc.hasDraft = data?.hasDraft ?? false
    doc.draftTitle = undefined
    doc.reading = doc.published
    doc.state = 'clean'
    // Keep recents in acceptance order without delaying focus for a metadata write.
    // The workspace drains these acknowledgements before reading recents or closing.
    if (next) visits = visits.then(() => invoke<void>('mark_opened', { id: next.id })).catch(notify)
  }

  function editTitle(title: string) {
    if (!doc.active || doc.reading) return
    if (doc.published) doc.draftTitle = title
    else doc.active.title = title
    changed(true)
  }

  // A successful database replacement invalidates even matching numeric IDs.
  function reset() {
    cancelTimers()
    doc.editorGroup++
    doc.body = emptyBody
    tasksUpdated = false
    doc.active = undefined
    doc.published = false
    doc.hasDraft = false
    doc.draftTitle = undefined
    doc.reading = false
    doc.state = 'clean'
  }

  return {
    editor,
    doc,
    dispose: cancelTimers,
    finishVisits: () => visits,
    changed,
    tasksSaved,
    editTitle,
    edit,
    preview,
    publishDocument,
    flush,
    select,
    reset,
  }
}

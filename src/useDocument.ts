import { computed, onScopeDispose, ref, shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import type DocumentStage from './components/DocumentStage.vue'
import type { Body, Doc } from './types'

const emptyBody: Body = { content: '', tag: null }

export function useDocument(notify: (message: unknown) => void) {
  const editor = shallowRef<InstanceType<typeof DocumentStage>>()
  const active = ref<Doc>()
  const body = shallowRef(emptyBody)
  let visits = Promise.resolve()
  const reading = ref(false)
  const editorGroup = ref(0)
  const state = ref<'clean' | 'dirty' | 'failed'>('clean')
  const status = computed(
    () => ({ clean: '已保存', dirty: '保存中…', failed: '保存失败，重试' })[state.value],
  )
  let revision = 0
  let writing: Promise<void> | undefined
  let debounce = 0
  let deadline = 0

  function cancelTimers() {
    window.clearTimeout(debounce)
    window.clearTimeout(deadline)
    deadline = 0
  }

  function changed() {
    if (reading.value || !active.value) return
    state.value = 'dirty'
    revision++
    window.clearTimeout(debounce)
    debounce = window.setTimeout(saveOnIdle, 800)
    // Constant typing must not postpone the first write indefinitely.
    if (!deadline) deadline = window.setTimeout(saveOnIdle, 5000)
  }

  function saveOnIdle() {
    flush().catch(notify)
  }

  async function persist() {
    while (state.value !== 'clean') {
      cancelTimers()
      const doc = active.value
      const page = editor.value
      if (!doc || !page || reading.value) throw new Error('编辑器尚未就绪，修改仍保留在当前页面')
      const pending = revision
      const { content: lake, plainText } = await page.snapshot()
      const tag = await invoke<string | null>('save_document', {
        id: doc.id,
        title: doc.title.trim() || '未命名文档',
        content: lake,
        plainText,
      })
      body.value = { content: lake, tag }
      // A change while serializing or writing needs its own snapshot.
      if (revision === pending) state.value = 'clean'
    }
  }

  function flush(): Promise<void> {
    if (writing) return writing
    if (state.value === 'clean') return Promise.resolve()
    writing = persist()
      .catch((error) => {
        cancelTimers()
        state.value = 'failed'
        throw error
      })
      .finally(() => {
        writing = undefined
      })
    return writing
  }

  async function loadBody(id: number): Promise<Body> {
    const cached = editor.value?.cachedBody(id)
    const result = await invoke<Body | { content: null; tag: string }>('load_document', {
      id,
      known: cached?.tag,
    })
    if (result.content !== null) return result
    if (!cached || !result.tag || cached.tag !== result.tag) throw new Error('文档读取失败，请重试')
    return cached
  }

  // The caller flushes before selecting another document.
  async function select(doc: Doc | undefined, superseded = () => false) {
    if (active.value && doc?.id === active.value.id) {
      active.value = doc
      return
    }
    const data = doc ? await loadBody(doc.id) : emptyBody
    if (superseded()) return
    // A pending IME commit or Lake image completion may arrive during the read.
    // Keep the outgoing editor alive until that final revision is durable.
    if (state.value !== 'clean' || writing) await flush()
    if (superseded()) return
    if (editor.value && !editor.value.reusable()) editorGroup.value++
    body.value = data
    active.value = doc
    reading.value = false
    state.value = 'clean'
    // Keep recents in acceptance order without delaying focus for a metadata write.
    // The workspace drains these acknowledgements before reading recents or closing.
    if (doc) visits = visits.then(() => invoke<void>('mark_opened', { id: doc.id })).catch(notify)
  }

  function editTitle(title: string) {
    if (!active.value) return
    active.value.title = title
    changed()
  }

  // A successful database replacement invalidates even matching numeric IDs.
  function reset() {
    cancelTimers()
    editorGroup.value++
    body.value = emptyBody
    active.value = undefined
    reading.value = false
    state.value = 'clean'
  }

  onScopeDispose(cancelTimers)
  return {
    editor,
    editorGroup,
    active,
    body,
    finishVisits: () => visits,
    reading,
    status,
    state,
    changed,
    editTitle,
    flush,
    select,
    reset,
  }
}

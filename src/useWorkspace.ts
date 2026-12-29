import { computed, nextTick, ref, shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import type { Doc, Move, Panel, Workspace } from './types'
import { useDocument } from './useDocument'

interface Question {
  label: string
  text?: string
  name?: string
  progress?: string
  danger?: boolean
  action: (name: string) => Promise<void>
}

export function useWorkspace(notify: (message: unknown) => void) {
  const session = useDocument(notify)
  const { active, select, flush, editor } = session
  const workspace = ref<Workspace>({
    books: [],
    baseId: null,
    activeId: null,
    docs: [],
    ancestors: [],
  })
  const book = computed(() =>
    workspace.value.books.find((item) => item.id === workspace.value.baseId),
  )
  const panel = ref<Panel>()
  const panelVersion = ref(0)
  const question = shallowRef<Question>()
  const loaded = ref(false)
  const busy = ref(false)
  const navigating = ref(false)
  let requested: Doc | undefined
  const progress = ref('')
  let pending: Promise<void> | undefined
  let focusTitle = false

  // Navigation, structural edits and backup share a single save barrier.
  function run(action: () => void | Promise<void>, message = '') {
    if (pending) return
    const previous = editor.value
    const previousId = active.value?.id
    busy.value = true
    const timer = window.setTimeout(() => {
      if (!progress.value) progress.value = message || '正在处理…'
    }, 450)
    pending = nextTick()
      .then(() => (navigating.value ? undefined : session.finishVisits()))
      .then(flush)
      .then(action)
      .finally(async () => {
        busy.value = false
        progress.value = ''
        window.clearTimeout(timer)
        await nextTick()
        pending = undefined
        if (focusTitle) {
          focusTitle = false
          editor.value?.focusTitle()
        } else if (
          (previous !== editor.value || previousId !== active.value?.id) &&
          !session.reading.value
        ) {
          editor.value?.focusBody()
        }
      })
      .catch(notify)
    return pending
  }

  async function close(destroy: () => Promise<void>) {
    if (pending) await pending
    await run(destroy, '正在保存并退出…')
  }

  async function load(baseId: number | null = null, focusId: number | null = null) {
    const data = await invoke<Workspace>('load_workspace', { baseId, focusId })
    const doc = data.docs.find((item) => item.id === data.activeId) ?? data.ancestors.at(-1)
    await select(doc)
    workspace.value = data
    loaded.value = true
  }

  function start() {
    return run(() => load(), '正在打开知识库…')
  }

  function openPanel(name: Panel) {
    run(() => {
      panel.value = name
    })
  }

  async function showResult(doc: Doc) {
    await load(doc.baseId, doc.id)
    panel.value = undefined
  }

  // Preserve the latest click while a prior read is in flight. An abandoned
  // result must not create an editor or enter the recently opened list.
  async function openDocument(doc: Doc) {
    if (navigating.value) {
      requested = doc
      return
    }
    if (pending || doc.id === active.value?.id) return
    navigating.value = true
    requested = doc
    await run(async () => {
      while (requested) {
        const next = requested
        requested = undefined
        try {
          await select(next, () => !!requested)
        } catch (error) {
          if (!requested) throw error
        }
      }
    })
    requested = undefined
    navigating.value = false
  }

  async function addDocument(baseId: number, parentId: number | null) {
    const id = await invoke<number>('create_document', { baseId, parentId })
    await load(baseId, id)
    focusTitle = true
  }

  function createDoc(parentId: number | null) {
    const baseId = workspace.value.baseId
    if (baseId !== null) run(() => addDocument(baseId, parentId))
    else editBook(true)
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

  function editBook(create: boolean) {
    const current = book.value
    if (create) {
      question.value = { label: '新建知识库', name: '', action: createBookWithDocument }
    } else if (current) {
      question.value = {
        label: '重命名知识库',
        name: current.name,
        async action(name) {
          await invoke('rename_book', { id: current.id, name })
          current.name = name
        },
      }
    }
  }

  function moveBook(id: number, position: number) {
    run(async () => {
      await invoke('move_book', { id, position })
      const { books } = workspace.value
      const index = books.findIndex((item) => item.id === id)
      if (index >= 0) books.splice(position, 0, ...books.splice(index, 1))
    })
  }

  function deleteBook() {
    const current = book.value
    if (!current) return
    question.value = {
      label: '删除知识库',
      text: '确认删除空知识库「' + current.name + '」？',
      danger: true,
      async action() {
        await invoke('delete_book', { id: current.id })
        await load()
      },
    }
  }

  function currentTitle(doc: Doc) {
    return active.value?.id === doc.id ? active.value.title : doc.title
  }

  function renameDoc(doc: Doc) {
    question.value = {
      label: '重命名文档',
      name: currentTitle(doc),
      async action(title) {
        await invoke('rename_document', { id: doc.id, title })
        doc.title = title
        if (active.value?.id === doc.id) active.value.title = title
      },
    }
  }

  function moveDoc(move: Move) {
    run(async () => {
      await invoke('move_document', { ...move })
      await load(workspace.value.baseId, active.value?.id)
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
      question.value = {
        label,
        text: `「${title}」${children}${warning}`,
        danger: true,
        async action() {
          await invoke(permanent ? 'purge_document' : 'trash_document', { id })
          if (permanent) panelVersion.value++
          else await load(workspace.value.baseId, active.value?.id)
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

  function recover() {
    question.value = {
      label: '从备份恢复',
      danger: true,
      progress: '正在校验并恢复备份…',
      text: '所选备份会替换全部知识库、文档和图片。恢复前会先校验备份，并为当前数据生成安全副本。',
      async action() {
        if (!(await invoke<boolean>('restore_database'))) return
        panel.value = undefined
        loaded.value = false
        // Restored primary keys may coincide with those of the old database.
        session.reset()
        await nextTick()
        await load()
        notify('已恢复全部知识库')
      },
    }
  }

  function confirmAction(name: string) {
    const prompt = question.value
    if (!prompt) return
    question.value = undefined
    run(() => prompt.action(name), prompt.progress)
  }

  return {
    ...session,
    workspace,
    book,
    panel,
    panelVersion,
    question,
    loaded,
    busy,
    navigating,
    openDocument,
    progress,
    start,
    close,
    openPanel,
    openResult: (doc: Doc) => run(() => showResult(doc)),
    addBook: (name: string) => run(() => createBookWithDocument(name)),
    switchBook: (id: number) => run(() => load(id)),
    toggleReading: () =>
      run(() => {
        session.reading.value = !session.reading.value
      }),
    editBook,
    moveBook,
    deleteBook,
    createDoc,
    renameDoc,
    moveDoc,
    removeDoc,
    restore,
    backup,
    recover,
    confirmAction,
  }
}

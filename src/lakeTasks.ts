import { invoke } from '@tauri-apps/api/core'
import type { Lake } from './lake'

interface Task {
  id: string
  index: number
  checked: boolean
}

// A viewer can have thousands of unmounted rows. Resolve the clicked item in
// Lake's model and let its task command paint the checkmark, including on remount.
export function readingTasks(
  root: HTMLElement,
  viewer: Lake,
  pageId: number,
  saved: (id: number) => void,
  fail: (message: string) => void,
) {
  const model = viewer.kernel.model.document
  let positions: Map<string, number> | undefined
  let pending = new Map<string, Task>()
  let writing: Promise<void> | undefined
  let timer = 0
  let disposed = false

  function click(event: MouseEvent) {
    if (!event.isTrusted || event.button !== 0 || !(event.target instanceof Element)) return
    const box = event.target.closest('ne-tli-i.ne-checkbox')
    const row = box?.nextElementSibling
    if (!row?.matches('ne-tli-c') || row.closest('[inert]')) return
    const task = model.getNodeById(row.getAttribute('data-lake-id') || row.id)
    if (!task?.isConnected || task.nodeName !== 'tli') return
    event.preventDefault()
    event.stopPropagation()

    const { id } = task
    const checked = !task.attrs.checked
    // Reading never inserts or reorders rows. Index them once, on first use.
    if (!positions) {
      positions = new Map()
      const rows = model.getNodesByName('tli')
      for (let i = 0; i < rows.length; i++) positions.set(rows[i].id, i)
    }
    const index = positions.get(id)
    if (index === undefined || !viewer.execCommand('taskStatus', id, checked)) {
      fail('无法更新待办，请重新打开文档')
      return
    }

    // A pair of clicks before the next write cancels out.
    if (!pending.delete(id)) pending.set(id, { id, index, checked })
    if (!timer && !writing) timer = window.setTimeout(flush, 150)
  }

  async function write() {
    while (pending.size) {
      const batch = pending
      pending = new Map()
      try {
        await invoke('set_document_tasks', { id: pageId, tasks: [...batch.values()] })
      } catch (error) {
        if (disposed) return
        // Roll back to the last durable state, including clicks during this write.
        for (const [id, task] of batch) pending.set(id, task)
        for (const { id, checked } of pending.values()) {
          viewer.execCommand('taskStatus', id, !checked)
        }
        pending.clear()
        fail('待办保存失败，已恢复原状态。' + String(error))
        return
      }
      saved(pageId)
    }
  }

  function flush() {
    window.clearTimeout(timer)
    timer = 0
    if (!writing && pending.size) {
      writing = write().finally(() => {
        writing = undefined
      })
    }
    return writing
  }

  root.addEventListener('click', click, true)
  return {
    pendingInput: flush,
    dispose() {
      disposed = true
      root.removeEventListener('click', click, true)
      flush()
    },
  }
}

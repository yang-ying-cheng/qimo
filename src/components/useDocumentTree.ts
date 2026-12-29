import { onScopeDispose, reactive, ref, shallowRef, triggerRef, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import type { Doc, Workspace } from '../types'

type Parent = number | null
type More = { parent: Parent; depth: number; loading: boolean; failed: boolean; gap: boolean }
type Level = { items: Doc[]; pin?: Doc; more?: More }
type Row = { doc: Doc; depth: number } | More

const PAGE_SIZE = 80

// Keep only loaded siblings. A pinned search match is independent of the page cursor.
export function useDocumentTree(workspace: () => Workspace, notify: (error: unknown) => void) {
  const levels = new Map<Parent, Level>()
  const open = reactive(new Set<number>())
  const ready = ref(0)
  const rows = shallowRef<Row[]>([])
  let generation = 0

  function addLevel(parent: Parent, items: Doc[] = [], pin?: Doc) {
    const gap = pin && !items.some((doc) => doc.id === pin.id) ? pin : undefined
    const more =
      parent !== null || items.length === PAGE_SIZE
        ? reactive({ parent, depth: 0, loading: false, failed: false, gap: !!gap })
        : undefined
    const level = { items, pin: gap, more }
    levels.set(parent, level)
    return level
  }

  // Build just the expanded branch. The stack handles deeply nested outlines.
  function flatten(parent: Parent = null, depth = 0) {
    const result: Row[] = []
    const stack: Row[] = []
    function append(parent: Parent, depth: number) {
      const level = levels.get(parent)
      if (!level) return
      if (level.pin) stack.push({ doc: level.pin, depth })
      if (level.more) {
        level.more.depth = depth
        stack.push(level.more)
      }
      for (let i = level.items.length - 1; i >= 0; i--) {
        stack.push({ doc: level.items[i], depth })
      }
    }
    append(parent, depth)
    while (stack.length) {
      const row = stack.pop()!
      result.push(row)
      if ('doc' in row && open.has(row.doc.id)) append(row.doc.id, row.depth + 1)
    }
    return result
  }

  async function replace(data: Workspace) {
    const token = ++generation
    levels.clear()
    open.clear()
    addLevel(null, Array.from(data.docs), data.ancestors[0])
    for (const doc of data.ancestors) {
      if (doc.parentId === null) continue
      open.add(doc.parentId)
      addLevel(doc.parentId, [], doc)
    }
    rows.value = flatten()
    // A deep match only needs immediate siblings. More distant ancestors remain pageable.
    await Promise.all(Array.from(open).slice(-4).map(loadMore))
    if (token === generation) ready.value = token
  }

  watch(workspace, replace, { immediate: true })
  onScopeDispose(() => generation++)

  async function loadMore(parent: Parent) {
    const level = levels.get(parent)
    const { baseId } = workspace()
    if (!baseId || !level?.more || level.more.loading) return
    const marker = level.more
    marker.loading = true
    marker.failed = false
    const token = generation
    try {
      const next = await invoke<Doc[]>('list_children', {
        baseId,
        parentId: parent,
        afterId: level.items.at(-1)?.id ?? null,
      })
      if (token !== generation) return
      const pin = level.pin
      const added = pin ? next.map((doc) => (pin.id === doc.id ? pin : doc)) : next
      level.items.push(...added)
      if (next.length < PAGE_SIZE) level.more = undefined
      if (pin && added.includes(pin)) {
        level.pin = undefined
        marker.gap = false
        rows.value = flatten()
        return
      }

      // A collapsed branch retains the new page for the next expand.
      const at = rows.value.lastIndexOf(marker)
      if (at === -1) return
      const entries = added.map((doc) => ({ doc, depth: marker.depth }))
      rows.value.splice(at, level.more ? 0 : 1, ...entries)
      triggerRef(rows)
    } catch (error) {
      if (token !== generation) return
      marker.failed = true
      notify(error)
    } finally {
      marker.loading = false
    }
  }

  // In preorder, all descendants occupy a single contiguous range.
  function branchEnd(index: number) {
    const depth = rows.value[index].depth
    let end = index + 1
    while (end < rows.value.length && rows.value[end].depth > depth) end++
    return end
  }

  function toggle(row: Extract<Row, { doc: Doc }>) {
    const index = rows.value.indexOf(row)
    if (index < 0) return
    const id = row.doc.id
    const first = index + 1
    if (open.delete(id)) {
      rows.value.splice(first, branchEnd(index) - first)
    } else {
      open.add(id)
      const level = levels.get(id) ?? addLevel(id)
      if (!level.items.length) void loadMore(id)
      const branch = flatten(id, row.depth + 1)
      // Avoid the argument count limit when re-opening a very wide branch.
      if (branch.length > 4096) {
        rows.value = rows.value.slice(0, first).concat(branch, rows.value.slice(first))
        return
      }
      rows.value.splice(first, 0, ...branch)
    }
    triggerRef(rows)
  }

  return { rows, open, toggle, loadMore, ready, branchEnd }
}

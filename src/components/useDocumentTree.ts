import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { externalStore } from '../externalStore'
import type { Doc, Workspace } from '../types'

type Parent = number | null
type More = { parent: Parent; depth: number; loading: boolean; failed: boolean; gap: boolean }
type Level = { items: Doc[]; pin?: Doc; more?: More }
export type DocumentRow = { doc: Doc; depth: number }
type Row = DocumentRow | More

const PAGE_SIZE = 80
const PAGE_CONCURRENCY = 4

// Both panes reuse the same document objects and in-flight reads. Their cursors
// are independent, so fetching a page in one pane never inserts rows in the other.
function createPageReader(baseId: number | null) {
  const pages = new Map<string, Promise<Doc[]>>()
  return (parentId: Parent, afterId: number | null) => {
    const key = parentId + '/' + afterId
    let page = pages.get(key)
    if (!page) {
      page = invoke<Doc[]>('list_children', { baseId, parentId, afterId }).catch((error) => {
        pages.delete(key)
        throw error
      })
      pages.set(key, page)
    }
    return page
  }
}

// Keep only loaded siblings. A pinned search match is independent of the page cursor.
function createTree(
  {
    baseId,
    docs,
    ancestors,
    initialChildren,
  }: Pick<Workspace, 'baseId' | 'docs' | 'ancestors' | 'initialChildren'>,
  notify: (error: unknown) => void,
  readPage: ReturnType<typeof createPageReader>,
  lazyRoot = false,
) {
  const levels = new Map<Parent, Level>()
  const revision = externalStore(0)
  const refresh = () => revision.set(revision.get() + 1)
  // Expand-all also applies to pages that have yet to enter the viewport.
  let defaultOpen = false
  const exceptions = new Set<number>()
  const isOpen = (id: number) => defaultOpen !== exceptions.has(id)
  let rootBranches = 0
  let expandedRoots = 0
  let pending = 0
  let generation = 0
  let ready = false

  function countRoot(doc: Doc) {
    if (!doc.hasChildren) return
    rootBranches++
    if (isOpen(doc.id)) expandedRoots++
  }

  function addLevel(parent: Parent, items: Doc[] = [], pin?: Doc) {
    const gap = pin && !items.some((doc) => doc.id === pin.id) ? pin : undefined
    const more =
      !initialChildren && (lazyRoot || parent !== null || items.length === PAGE_SIZE)
        ? { parent, depth: 0, loading: false, failed: false, gap: !!gap }
        : undefined
    const level = { items, pin: gap, more }
    levels.set(parent, level)
    return level
  }

  // Build just the expanded branch. The stack handles deeply nested outlines.
  function flatten(source: Level, depth = 0) {
    const result: Row[] = []
    const stack: Row[] = []
    function append(level: Level, depth: number) {
      if (level.pin) stack.push({ doc: level.pin, depth })
      if (level.more) {
        level.more.depth = depth
        stack.push(level.more)
      }
      for (let i = level.items.length - 1; i >= 0; i--) {
        stack.push({ doc: level.items[i], depth })
      }
    }
    append(source, depth)
    while (stack.length) {
      const row = stack.pop()!
      result.push(row)
      if ('doc' in row && row.doc.hasChildren && isOpen(row.doc.id)) {
        append(levels.get(row.doc.id) ?? addLevel(row.doc.id), row.depth + 1)
      }
    }
    return result
  }

  const roots = addLevel(null, docs.slice(), initialChildren ? undefined : ancestors[0])
  if (initialChildren) {
    // Small, unvisited books include every child in sibling order.
    for (const doc of initialChildren) {
      if (doc.parentId !== null) exceptions.add(doc.parentId)
      const level = levels.get(doc.parentId) ?? addLevel(doc.parentId)
      level.items.push(doc)
    }
  } else {
    for (const doc of ancestors) {
      if (doc.parentId === null) continue
      exceptions.add(doc.parentId)
      addLevel(doc.parentId, [], doc)
    }
  }
  roots.items.forEach(countRoot)
  if (roots.pin) countRoot(roots.pin)
  let rows = flatten(roots)
  if (initialChildren || !exceptions.size) ready = true

  function start() {
    const token = ++generation
    // A deep match only needs immediate siblings. More distant ancestors remain pageable.
    if (!ready) {
      void Promise.all(Array.from(exceptions).slice(-PAGE_CONCURRENCY).map(loadMore)).then(() => {
        if (token !== generation) return
        ready = true
        refresh()
      })
    }
    return () => {
      generation++
      pending = 0
      for (const level of levels.values()) {
        if (level.more) level.more.loading = false
      }
    }
  }

  async function loadMore(parent: Parent) {
    const level = levels.get(parent)
    if (!baseId || !level?.more || level.more.loading) return
    const marker = level.more
    pending++
    marker.loading = true
    marker.failed = false
    refresh()
    const token = generation
    try {
      const next = await readPage(parent, level.items.at(-1)?.id ?? null)
      if (token !== generation) return
      const pin = level.pin
      const added = pin ? next.map((doc) => (pin.id === doc.id ? pin : doc)) : next
      if (parent === null) {
        for (const doc of added) if (doc !== pin) countRoot(doc)
      }
      level.items.push(...added)
      if (next.length < PAGE_SIZE) level.more = undefined
      if (pin && added.includes(pin)) {
        level.pin = undefined
        marker.gap = false
        rows = flatten(roots)
        return
      }

      // A collapsed branch retains the new page for the next expand.
      const at = rows.lastIndexOf(marker)
      if (at === -1) return
      const entries = flatten({ items: added }, marker.depth)
      insert(at, entries, level.more ? 0 : 1)
    } catch (error) {
      if (token !== generation) return
      marker.failed = true
      notify(error)
    } finally {
      if (token === generation) {
        pending--
        marker.loading = false
        refresh()
      }
    }
  }

  // In preorder, all descendants occupy a single contiguous range.
  function branchEnd(index: number) {
    const depth = rows[index].depth
    let end = index + 1
    while (end < rows.length && rows[end].depth > depth) end++
    return end
  }

  // A cached subtree can be too wide for a single spread into splice.
  function insert(at: number, entries: Row[], remove = 0) {
    if (entries.length > 4096) rows = rows.slice(0, at).concat(entries, rows.slice(at + remove))
    else rows.splice(at, remove, ...entries)
  }

  function toggle(row: DocumentRow) {
    const index = rows.indexOf(row)
    if (index < 0) return
    const id = row.doc.id
    const wasOpen = isOpen(id)
    if (!exceptions.delete(id)) exceptions.add(id)
    if (row.depth === 0) expandedRoots += wasOpen ? -1 : 1
    if (wasOpen) {
      rows.splice(index + 1, branchEnd(index) - index - 1)
    } else {
      const level = levels.get(id) ?? addLevel(id)
      insert(index + 1, flatten(level, row.depth + 1))
    }
    refresh()
  }

  // A pinned search match can sit beyond an unloaded page. Only fetch
  // intervening siblings when a Shift-selection actually crosses that gap.
  async function range(start: number, end: number) {
    const selected: Doc[] = []
    const snapshot = rows.slice(start, end + 1)
    for (const row of snapshot) {
      if ('doc' in row) {
        selected.push(row.doc)
        continue
      }
      const level = levels.get(row.parent)
      if (!row.gap || !level?.pin) continue
      let after = level.items.at(-1)?.id ?? null
      while (true) {
        const page = await readPage(row.parent, after)
        const index = page.findIndex((doc) => doc.id === level.pin?.id)
        for (const doc of index < 0 ? page : page.slice(0, index)) selected.push(doc)
        if (index >= 0 || page.length < PAGE_SIZE) break
        const next = page.at(-1)?.id ?? null
        if (next === after) break
        after = next
      }
    }
    return selected
  }

  function reveal(id: number) {
    const locate = () => rows.findIndex((row) => 'doc' in row && row.doc.id === id)
    const index = locate()
    if (index >= 0) return index
    const parents = new Map<number, Parent>()
    for (const [parent, level] of levels) {
      for (const doc of level.items) parents.set(doc.id, parent)
      if (level.pin) parents.set(level.pin.id, parent)
    }
    if (!parents.has(id)) return -1
    let parent = parents.get(id)
    while (parent != null) {
      if (!isOpen(parent)) {
        if (parents.get(parent) === null) expandedRoots++
        if (defaultOpen) exceptions.delete(parent)
        else exceptions.add(parent)
      }
      parent = parents.get(parent)
    }
    rows = flatten(roots)
    refresh()
    return locate()
  }

  return {
    range,
    reveal,
    get rows() {
      return rows
    },
    get ready() {
      return ready
    },
    get expanded() {
      return expandedRoots > 0 || (!rootBranches && defaultOpen)
    },
    get autoExpand() {
      return defaultOpen
    },
    get expandable() {
      return rootBranches > 0 || !!roots.more
    },
    get pending() {
      return pending
    },
    useRevision: revision.useValue,
    start,
    isOpen,
    toggle,
    setAll(expanded: boolean) {
      defaultOpen = expanded
      exceptions.clear()
      expandedRoots = defaultOpen ? rootBranches : 0
      rows = flatten(roots)
      refresh()
    },
    loadMore,
    branchEnd,
  }
}

export function useDocumentTrees(
  { baseId, docs, ancestors, initialChildren }: Workspace,
  notify: (error: unknown) => void,
) {
  return useMemo(() => {
    const source = { baseId, docs, ancestors, initialChildren }
    const readPage = createPageReader(baseId)
    let home: Directory | undefined
    return {
      sidebar: createTree(source, notify, readPage),
      get home() {
        return (home ??= createTree(source, notify, readPage))
      },
    }
  }, [baseId, docs, ancestors, initialChildren, notify])
}

// Moving a note only needs the visible destination rows, never a workspace or body read.
export function useDestinationTree(baseId: number, notify: (error: unknown) => void) {
  return useMemo(() => createTree(
    { baseId, docs: [], ancestors: [] }, notify, createPageReader(baseId), true,
  ), [baseId, notify])
}

export type Directory = ReturnType<typeof createTree>

export function useTreeWindow(tree: Directory, rowHeight: number, visible = true) {
  const revision = tree.useRevision()
  useLayoutEffect(tree.start, [tree])
  const viewport = useRef<HTMLDivElement>(null)
  const [height, setHeight] = useState(600)
  const [scrollTop, setScrollTop] = useState(0)
  const { rows, loadMore } = tree
  const buffer = 8
  const fits = rows.length <= Math.ceil(height / rowHeight) + 2 * buffer
  const start = fits
    ? 0
    : Math.min(rows.length, Math.max(0, Math.floor(scrollTop / rowHeight) - buffer))
  const end = fits
    ? rows.length
    : Math.min(rows.length, Math.ceil((scrollTop + height) / rowHeight) + buffer)

  useLayoutEffect(() => {
    const el = viewport.current
    if (!el || !visible) return
    const observer = new ResizeObserver(([entry]) => setHeight(entry.contentRect.height))
    observer.observe(el)
    return () => observer.disconnect()
  }, [visible])

  useEffect(() => {
    if (!visible) return
    for (let i = start; i < end && tree.pending < PAGE_CONCURRENCY; i++) {
      const row = rows[i]
      if (!row || !('parent' in row) || row.loading || row.failed) continue
      if (!row.gap || tree.autoExpand) void loadMore(row.parent)
    }
  }, [tree, rows, revision, start, end, loadMore, visible])

  return { viewport, start, end, setScrollTop }
}

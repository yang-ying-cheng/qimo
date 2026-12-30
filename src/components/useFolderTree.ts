import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listTargets } from '../batch'
import type { Note, NoteRef } from '../note'
import { externalStore } from '../externalStore'
import type { FolderNavigation } from '../folderTypes'

type Entry = { name: string; directory: boolean }
type Page = { entries: Entry[]; total: number; positions?: (number | null)[] }
export type Branch = {
  path: string
  index: number
  total?: number
  pages: Map<number, Entry[]>
  children: Map<string, Branch>
  stale: boolean
  loading?: { refresh: boolean }
  error?: string
}
type Row = { branch: Branch; depth: number; index: number }
type Target = { branch: Branch; names: string[] }

// Matches the native directory page. File counts reserve scrollbar space, not JS objects.
const pageSize = 500
const rowHeight = 32
const overscan = 8
const pageStart = (index: number) => index - (index % pageSize)
const join = (branch: Branch, name: string) => (branch.path ? branch.path + '/' + name : name)

function newBranch(path: string, index: number): Branch {
  return { path, index, pages: new Map(), children: new Map(), stale: true }
}

function createFolderTree(id: string) {
  const root = newBranch('', 0)
  const revision = externalStore(0)
  const publish = () => revision.set(revision.get() + 1)
  let pending = 0
  let target: Target | undefined
  let reveal: { branch: Branch; index: number } | undefined

  // Only expanded branches and on-screen pages are retained. A collapsed subtree
  // is no longer reachable, even if its last page finishes loading later.
  function toggle(branch: Branch, name: string, index: number) {
    target = undefined
    if (branch.stale && branch.loading) branch.loading.refresh = true
    if (!branch.children.delete(name)) {
      branch.children.set(name, newBranch(join(branch, name), index))
    }
    publish()
  }

  function invalidate(paths: string[]) {
    const changed = new Set(paths)
    for (const path of paths) changed.add(path.substring(0, path.lastIndexOf('/')))
    function visit(branch: Branch) {
      if (!paths.length || changed.has(branch.path)) {
        branch.stale = true
        if (branch.loading) branch.loading.refresh = true
        branch.error = undefined
      }
      branch.children.forEach(visit)
    }
    visit(root)
    publish()
  }

  async function read(branch: Branch, offset: number) {
    // Coalesce watcher bursts while a very wide directory is being enumerated.
    const token = { refresh: false }
    branch.loading = token
    pending++
    const seek = target?.branch === branch ? target : undefined
    const locate = branch.stale ? [...branch.children.keys()] : []
    if (seek) locate.push(seek.names[0])
    try {
      const page = await invoke<Page>('list_folder', { id, path: branch.path, offset, locate })
      if (!branch.stale && branch.total !== page.total && branch.children.size) {
        // A change may reach the filesystem before the watcher forwards its event.
        branch.stale = true
        return
      }

      const position = (i: number) => {
        if (page.positions) return page.positions[i]
        const local = page.entries.findIndex((entry) => entry.name === locate[i])
        return local < 0 ? null : offset + local
      }

      if (branch.stale) {
        branch.pages.clear()
        branch.stale = false
        // An insertion/deletion can shift expanded directories outside this page.
        for (const [i, name] of locate.entries()) {
          const child = branch.children.get(name)
          if (!child) continue
          const index = position(i)
          if (index == null) branch.children.delete(name)
          else child.index = index
        }
      }
      branch.total = page.total
      branch.pages.set(offset, page.entries)
      if (seek && seek === target) {
        const index = position(locate.length - 1)
        const [name, ...names] = seek.names
        target = undefined
        if (index == null) return
        if (names.length) {
          const child = branch.children.get(name) ?? newBranch(join(branch, name), index)
          branch.children.set(name, child)
          target = { branch: child, names }
        } else {
          reveal = { branch, index }
        }
      }
    } catch (error) {
      if (token.refresh) return
      branch.error = String(error)
      branch.pages.clear()
      branch.children.clear()
      branch.total = 0
      if (target?.branch === branch) target = undefined
    } finally {
      branch.loading = undefined
      if (token.refresh) branch.stale = true
      pending--
      publish()
    }
  }

  function windowRows(first: number, last: number,
    span?: (branch: Branch, start: number, end: number) => void) {
    const rows: Row[] = []
    const branches: Branch[] = []
    const visible = new Map<Branch, Set<number>>()
    let total = 0
    let focus: number | undefined

    function visit(branch: Branch, depth: number) {
      branches.push(branch)
      let offset = 0
      function append(end: number) {
        const start = total - offset
        if (reveal?.branch === branch && reveal.index >= offset && reveal.index < end) {
          focus = start + reveal.index
        }
        const until = Math.min(end, last - start)
        const begin = Math.max(offset, first - start)
        if (span && begin < until) span(branch, begin, until)
        for (let index = begin; !span && index < until; index++) {
          rows.push({ branch, depth, index })
          if (!visible.has(branch)) visible.set(branch, new Set())
          visible.get(branch)!.add(pageStart(index))
        }
        total += end - offset
        offset = end
      }
      const children = [...branch.children.values()].sort((a, b) => a.index - b.index)
      for (const child of children) {
        append(child.index + 1)
        visit(child, depth + 1)
      }
      append(Math.max(1, branch.total ?? 0))
    }
    visit(root, 0)

    function load() {
      if (target && !branches.includes(target.branch)) target = undefined
      for (const branch of branches) {
        const pages = visible.get(branch)
        // Keep the pages just located via a link until scrolling to its destination.
        if (!target && focus === undefined) {
          for (const offset of branch.pages.keys()) {
            if (!pages?.has(offset)) branch.pages.delete(offset)
          }
        }
        if (pending >= 4 || branch.error || branch.loading) continue
        const missing = pages && [...pages].find((offset) => !branch.pages.has(offset))
        if (branch.stale || target?.branch === branch || missing !== undefined) {
          void read(branch, missing ?? pages?.values().next().value ?? 0)
        }
      }
    }

    return { rows, total, focus, load }
  }

  // Selection follows visible order across expanded branches. Do not pin
  // off-screen page objects or enumerate the rest of a wide folder.
  async function range(first: number, last: number) {
    const spans: { directory: string; start: number; end: number }[] = []
    windowRows(first, last + 1, (branch, start, end) => spans.push({ directory: branch.path, start, end }))
    const notes: Note[] = []
    for (const { directory, start, end } of spans) {
      for (let offset = start; offset < end; offset += 100000) {
        const limit = Math.min(100000, end - offset)
        const rows = await listTargets({ folderId: id }, { directory }, offset, limit, true)
        for (const row of rows) if (row.path) notes.push({ folderId: id, path: row.path, title: row.title })
      }
    }
    return notes
  }

  return {
    range,
    useRevision: revision.useValue,
    expanded: () => root.children.size > 0,
    windowRows,
    invalidate,
    toggle,
    collapseAll() {
      target = undefined
      root.children.clear()
      publish()
    },
    seek(path?: string) {
      reveal = undefined
      target = path ? { branch: root, names: path.split('/') } : undefined
      if (target) publish()
    },
  }
}

export function useFolderTree(
  id: string,
  { file, subscribe }: FolderNavigation,
  visible: boolean,
) {
  const [tree] = useState(() => createFolderTree(id))
  const revision = tree.useRevision()
  const viewport = useRef<HTMLDivElement>(null)
  const [height, setHeight] = useState(600)
  const [first, setFirst] = useState(0)
  const setTop = (top: number) => setFirst(Math.floor(top / rowHeight))
  const start = Math.max(0, first - overscan)
  const end = first + Math.ceil(height / rowHeight) + 1 + overscan
  const { rows, total, focus, load } = useMemo(
    () => tree.windowRows(start, end),
    [tree, revision, start, end],
  )

  useLayoutEffect(() => subscribe(tree.invalidate), [subscribe, tree])
  useLayoutEffect(() => {
    function reveal(event: Event) {
      const note = (event as CustomEvent<NoteRef>).detail
      if (note.folderId === id) tree.seek(note.path)
    }
    const refresh = () => tree.invalidate([])
    window.addEventListener('qimo-reveal-note', reveal)
    window.addEventListener('qimo-batch-changed', refresh)
    return () => {
      window.removeEventListener('qimo-reveal-note', reveal)
      window.removeEventListener('qimo-batch-changed', refresh)
    }
  }, [id, tree])
  useLayoutEffect(() => {
    const el = viewport.current
    if (!visible || !el) return
    const observer = new ResizeObserver(([entry]) => setHeight(entry.contentRect.height))
    observer.observe(el)
    return () => observer.disconnect()
  }, [visible])

  useLayoutEffect(() => {
    // Clicking an existing row must not trigger an extra directory read.
    if (!file) return tree.seek()
    const index = rows.findIndex((row) => entryAt(row)?.path === file)
    tree.seek(index >= 0 ? undefined : file)
    const el = viewport.current
    const y = (start + index) * rowHeight
    if (el && index >= 0 && (y + rowHeight <= el.scrollTop || y >= el.scrollTop + el.clientHeight)) {
      el.scrollTop = Math.max(0, y - el.clientHeight / 2)
    }
  }, [file, tree])

  useLayoutEffect(() => {
    const el = viewport.current
    if (!el || !visible) return
    if (focus !== undefined) {
      tree.seek()
      el.scrollTop = Math.max(0, focus * rowHeight - el.clientHeight / 2)
    }
    setTop(el.scrollTop)
  }, [visible, tree, focus, total])

  useEffect(() => {
    if (visible) load()
  }, [visible, load])

  return {
    tree,
    viewport,
    setTop,
    rows,
    start,
    before: Math.min(start, total) * rowHeight,
    after: Math.max(0, total - end) * rowHeight,
  }
}

export function entryAt({ branch, index }: Row) {
  const offset = pageStart(index)
  const entry = branch.pages.get(offset)?.[index - offset]
  if (entry) return { ...entry, path: join(branch, entry.name) }
}

import { preferences } from './preferences'
import { externalStore } from './externalStore'
import { noteKey, type Note, type NoteLocation, type NoteRef, type OpenMode } from './note'
import type { ReadingPosition } from './readingPosition'

export type ViewMode = 'read' | 'edit' | 'source'
export interface Tab {
  key: string
  note?: Note
  mode?: ViewMode
  pinned?: boolean
  outline?: boolean
  position?: ReadingPosition
  destination?: NoteLocation
}
interface Session {
  items: Tab[]
  active?: string
}
export type CloseGroup = 'one' | 'others' | 'right' | 'all'
export type Change = { from?: NoteRef; to?: NoteRef; title?: string }
const sessionKey = 'tabs.v1'

function restore(): Session {
  if (!preferences.get().restoreTabs) return { items: [] }
  try {
    const { items, active } = JSON.parse(localStorage.getItem(sessionKey) || '{}')
    if (Array.isArray(items) && items.every((tab: Tab) => tab.note ? tab.key === noteKey(tab.note) : tab.key.startsWith('blank:')))
      return { items, active }
  } catch {
    // Ignore damaged window state. Notes still load through the normal workspace path.
  }
  return { items: [] }
}

export function createTabs() {
  const state = externalStore(restore())
  const closed: Tab[] = []
  let replaced: { before: Tab; key: string; time: number } | undefined
  let timer = 0
  let sequence = 0
  function persist() {
    window.clearTimeout(timer)
    try {
      if (!preferences.get().restoreTabs) localStorage.removeItem(sessionKey)
      else localStorage.setItem(sessionKey, JSON.stringify(state.get()))
    } catch {
      // Tab restoration is optional when WebKit storage is unavailable.
    }
  }
  function set(next: Session) {
    state.set(next)
    window.clearTimeout(timer)
    timer = window.setTimeout(persist, 350)
  }
  function find(key = state.get().active) {
    return state.get().items.find((tab) => tab.key === key)
  }
  // Scroll position is never rendered. Updating it should not repaint every tab.
  function remember(key: string, position: ReadingPosition) {
    const item = find(key)
    if (item) item.position = position
  }
  function update(key: string, patch: Partial<Tab>) {
    const { items, active } = state.get()
    set({ active, items: items.map((item) => item.key === key ? { ...item, ...patch } : item) })
  }
  function add(tab: Tab, mode: OpenMode = 'new') {
    const { items, active } = state.get()
    const next = items.slice()
    const index = items.findIndex((item) => item.key === tab.key)
    const current = items.findIndex((item) => item.key === active)
    if (index >= 0) {
      if (mode === 'background') return
      next[index] = { ...items[index], ...tab }
      // A double click follows the first, single-click navigation.
      if (mode === 'new' && replaced?.key === tab.key && performance.now() - replaced.time < 650 &&
        !find(replaced.before.key)) next.splice(index, 0, replaced.before)
    } else if (mode === 'current' && current >= 0 && !items[current].pinned) {
      replaced = { before: items[current], key: tab.key, time: performance.now() }
      next[current] = tab
      set({ active: tab.key, items: next })
      return
    } else if (tab.pinned) {
      next.splice(next.filter((item) => item.pinned).length, 0, tab)
    } else next.push(tab)
    replaced = undefined
    set({ items: next, active: mode === 'background' ? active : tab.key })
  }
  function open(note: Note, mode: OpenMode, view?: ViewMode, destination?: NoteLocation) {
    const key = noteKey(note)
    const outline = find(key)?.outline ?? (localStorage.getItem('outline') === 'true')
    add({ key, note, outline, destination, ...(view ? { mode: view } : {}) }, mode)
  }
  function blank() {
    add({ key: 'blank:' + Date.now() + ':' + ++sequence })
  }
  function deactivate() {
    if (state.get().active) set({ items: state.get().items })
  }
  // A close is committed only after the replacement note has loaded successfully.
  function closing(key: string, group: CloseGroup) {
    const { items, active } = state.get()
    const at = items.findIndex((item) => item.key === key)
    const removed = items.filter((tab, index) => {
      if (group === 'one') return tab.key === key
      if (tab.pinned) return false
      if (group === 'others') return tab.key !== key
      return group === 'all' || index > at
    })
    const keys = new Set(removed.map((tab) => tab.key))
    const remaining = items.filter((tab) => !keys.has(tab.key))
    const switching = !!active && keys.has(active)
    const next = switching ? (remaining.find((tab) => tab.key === key) ??
      remaining[Math.min(remaining.length - 1, Math.max(0, at))]) : find()
    return {
      switching, next,
      commit() {
        closed.unshift(...removed.filter((tab) => tab.note).reverse().slice(0, 30))
        closed.splice(30)
        replaced = undefined
        set({ items: remaining, active: next?.key })
      },
    }
  }
  function remap(changes: Change[], remove?: (note: Note) => boolean) {
    const { items, active } = state.get()
    // A batch may span an entire library. Keep only changes to actual tabs.
    const interested = new Set([...items, ...closed].map((item) => item.key))
    const byKey = new Map<string, Change>()
    for (const change of changes) {
      if (!change.from) continue
      const key = noteKey(change.from)
      if (interested.has(key)) byKey.set(key, change)
    }
    const seen = new Set<string>()
    let selected: string | undefined
    function map(tab: Tab): Tab[] {
      if (!tab.note) return [tab]
      const change = byKey.get(tab.key)
      if (remove?.(tab.note) || (change && !change.to)) return []
      if (!change?.to) return [tab]
      const note = {
        ...change.to,
        title: change.title || tab.note.title,
        baseId: tab.note.baseId,
        subtitle: change.to.path ?? tab.note.subtitle,
      }
      return [{ ...tab, note, key: noteKey(note) }]
    }
    const next = items.flatMap((tab) => {
      const updated = map(tab)[0]
      if (active === tab.key) selected = updated?.key
      if (!updated || seen.has(updated.key)) return []
      seen.add(updated.key)
      return [updated]
    })
    closed.splice(0, closed.length, ...closed.flatMap(map))
    replaced = undefined
    set({ items: next, active: selected })
  }
  function reorder(key: string, into: string) {
    const { items, active } = state.get()
    const source = find(key)
    const target = find(into)
    if (!source || !target || !!source.pinned !== !!target.pinned || key === into) return
    const next = items.filter((item) => item !== source)
    next.splice(items.indexOf(target), 0, source)
    set({ items: next, active })
  }
  function pin(key: string) {
    const { items, active } = state.get()
    const source = find(key)
    if (!source) return
    const next = items.filter((item) => item !== source)
    next.splice(next.filter((item) => item.pinned).length, 0, { ...source, pinned: !source.pinned })
    set({ items: next, active })
  }
  return { state, persist, find, remember, update, open, blank, deactivate, add, closing, remap, closed, reorder, pin }
}
export type Tabs = ReturnType<typeof createTabs>

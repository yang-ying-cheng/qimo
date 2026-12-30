import { invoke } from '@tauri-apps/api/core'
import { currentNote, noteKey, openNote, type NoteRef, type OpenMode } from './note'

export interface Reference {
  target: NoteRef | null
  title: string
  label: string
  href: string
  draft: boolean
}

export const localUrl = /^(?:https:\/\/qimo\.invalid\/|qimo:\/\/)(?:files|documents|wiki)\//
export const isReference = (url: string) =>
  localUrl.test(url) || (!/^(?:[a-z][a-z0-9+.-]*:|\/|\\)/i.test(url) && /\.md(?:[#?]|$)/i.test(url))

function encodePath(path: string) {
  return path.split('/').map((part) => encodeURIComponent(part).replace(/\(/g, '%28').replace(/\)/g, '%29')).join('/')
}

function fragment(heading: string) {
  return heading ? '#' + encodeURIComponent(heading).replace(/\(/g, '%28').replace(/\)/g, '%29') : ''
}

export function noteUrl(to: NoteRef, heading = '', wiki = false) {
  const path = to.id === undefined ? 'files/' + to.folderId + '/' + encodePath(to.path) : 'documents/' + to.id
  return 'https://qimo.invalid/' + path + (wiki ? '?wiki=1' : '') + fragment(heading)
}

export function markdownLink(source: NoteRef, to: NoteRef, label: string, heading: string, wiki: boolean) {
  let href = noteUrl(to, heading).replace('https://qimo.invalid/', 'qimo://')
  if (source.folderId && source.folderId === to.folderId) {
    const dir = source.path.split('/').slice(0, -1)
    const path = to.path.split('/')
    let i = 0
    while (i < dir.length && i < path.length - 1 && dir[i] === path[i]) i++
    href = '../'.repeat(dir.length - i) + encodePath(path.slice(i).join('/')) + fragment(heading)
  }
  const title = label.replace(/\r?\n/g, ' ').replace(/[\\[\]|]/g, '\\$&')
  return wiki ? '[[' + href + '|' + title + ']]' : '[' + title + '](' + href + ')'
}

export function modeFor(event: Pick<MouseEvent, 'metaKey' | 'ctrlKey' | 'shiftKey' | 'button'>): OpenMode {
  return event.button === 1 || event.metaKey || event.ctrlKey
    ? event.shiftKey ? 'background' : 'new'
    : 'current'
}

export function headingOf(href: string) {
  const at = href.indexOf('#')
  if (at < 0) return
  const value = href.slice(at + 1)
  try {
    return decodeURIComponent(value)
  } catch {
    return value
  }
}

export const lookupReference = (source: NoteRef, href: string) =>
  invoke<Reference>('reference_preview', { source, href })

export async function followReference(source: NoteRef, href: string, mode: OpenMode = 'current') {
  const result = await lookupReference(source, href)
  const active = currentNote.get()
  if (!active || noteKey(active) !== noteKey(source)) return
  if (result.target) {
    openNote({ ...result.target, title: result.title }, mode, { heading: headingOf(href), draft: result.draft })
  } else {
    window.dispatchEvent(new CustomEvent('qimo-repair-link', { detail: { ...result, href } }))
  }
}

// Lake renders links as <ne-link id> and stores the destination in its model.
// Keeping a resolver per root also handles recycled virtual rows without a DOM scan.
export const linkResolvers = new WeakMap<Element, {
  href: (id: string) => string | undefined
  selectTrigger: () => void
}>()

export function linkedElement(target: EventTarget | null) {
  if (!(target instanceof Element) || target.closest('[inert]')) return
  const link = target.closest<HTMLElement>('.markdown-body a[data-href],.lake-root ne-link,.lake-root a[href]')
  if (!link) return
  const root = link.closest('.lake-root')
  const href = (root && linkResolvers.get(root)?.href(link.id)) || link.dataset.href || link.getAttribute('href')
  if (href && isReference(href)) return { link, href }
}

export type Insertion = {
  selected: string
  bounds: DOMRect
  restore: () => void
  insert: (source: NoteRef, to: NoteRef, title: string, heading: string) => void
}

const fieldSelector = '.markdown-editor,.lake-root .ne-engine[contenteditable=true]'

export function insertionPoint(trigger: boolean): Insertion | undefined {
  const field = [...document.querySelectorAll<HTMLElement>(fieldSelector)]
    .find((node) => !node.closest('[inert]') && node.getClientRects().length)
  if (!field) return
  const wiki = () => localStorage.getItem('wikiLinks') === 'true'
  if (field instanceof HTMLTextAreaElement) {
    const end = field.selectionEnd
    const start = field.selectionStart - (trigger ? 2 : 0)
    if (trigger && (start < 0 || field.value.slice(start, end) !== '[[')) return
    const selected = trigger ? '' : field.value.slice(start, end)
    const restore = () => {
      field.focus({ preventScroll: true })
      field.setSelectionRange(start + (trigger ? 2 : 0), end)
    }
    return {
      selected, bounds: field.getBoundingClientRect(), restore,
      insert(source, to, title, heading) {
        if (!field.isConnected || field.closest('[inert]')) throw new Error('文档已切换，未插入链接')
        const text = markdownLink(source, to, title, heading, wiki())
        restore()
        field.setSelectionRange(start, end)
        if (!document.execCommand('insertText', false, text)) {
          field.setRangeText(text, start, end, 'end')
          field.dispatchEvent(new InputEvent('input', { bubbles: true, data: text }))
        }
      },
    }
  }

  const selection = window.getSelection()
  if (!selection) return
  const range = selection.rangeCount && field.contains(selection.anchorNode)
    ? selection.getRangeAt(0).cloneRange()
    : document.createRange()
  if (!field.contains(range.startContainer)) {
    if (trigger) return
    range.selectNodeContents(field.lastElementChild || field)
    range.collapse(false)
  }
  const selected = range.toString()
  const bounds = range.getBoundingClientRect()
  if (trigger) {
    const { startContainer: node, startOffset: pos } = range
    if (!range.collapsed || !(node instanceof Text) || pos < 2 || node.data.slice(pos - 2, pos) !== '[[') return
    if (node.parentElement?.closest('ne-link, ne-code, ne-card, code, pre')) return
  }
  const restore = () => {
    if (!field.isConnected || field.closest('[inert]') || !field.contains(range.startContainer)) return
    field.focus({ preventScroll: true })
    selection.removeAllRanges()
    selection.addRange(range.cloneRange())
  }
  return {
    selected, bounds: bounds.height ? bounds : field.getBoundingClientRect(), restore,
    insert(source, to, title, heading) {
      restore()
      if (!field.contains(selection.anchorNode) || !field.contains(range.startContainer)) throw new Error('光标位置已改变，请重新插入')
      if (trigger) {
        const { startContainer: node, startOffset: pos } = range
        if (!(node instanceof Text) || node.data.slice(pos - 2, pos) !== '[[') throw new Error('光标位置已改变，请重新插入')
        const bridge = linkResolvers.get(field.closest('.lake-root')!)
        if (!bridge) throw new Error('编辑器已关闭')
        bridge.selectTrigger()
      }
      // Use Lake's normal paste transaction for model updates, undo and autosave.
      const link = document.createElement('a')
      link.href = noteUrl(to, heading, !!source.folderId && wiki())
      link.textContent = title
      const data = new DataTransfer()
      data.setData('text/html', link.outerHTML)
      data.setData('text/plain', title)
      field.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: data }))
    },
  }
}

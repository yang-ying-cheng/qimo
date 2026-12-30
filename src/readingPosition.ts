import { markSearch } from './search'
import type { NoteLocation } from './note'

export interface ReadingPosition {
  top: number
  left: number
  anchor?: string
  delta?: number
  caret?: { block: string; offset: number; path: number[] }
}

export function visiblePage() {
  return document.querySelector<HTMLElement>('.desk .page-scroll:not(.doc-layer[inert] *, [hidden] *)')
}

// Store a small DOM address instead of a Range, which retains the entire editor.
export function capturePosition(): ReadingPosition | undefined {
  const page = visiblePage()
  if (!page) return
  const position: ReadingPosition = { top: page.scrollTop, left: page.scrollLeft }
  if (page instanceof HTMLTextAreaElement) {
    position.caret = { block: '', path: [], offset: page.selectionStart }
    return position
  }
  const field = document.activeElement
  if (field instanceof HTMLInputElement && field.matches('.page-title') && page.contains(field)) {
    position.caret = { block: ':title', path: [], offset: field.selectionStart ?? 0 }
    return position
  }
  if (position.top > 0) {
    const rect = page.getBoundingClientRect()
    const anchor = document.elementFromPoint(rect.x + rect.width / 2, rect.y + 20)
      ?.closest<HTMLElement>('[ne-role="render-unit"][id], article.markdown-body > [id]')
    if (anchor && page.contains(anchor)) {
      position.anchor = anchor.id
      position.delta = anchor.getBoundingClientRect().top - rect.top
    }
  }
  const selection = window.getSelection()
  let node = selection?.focusNode
  const parent = node instanceof Element ? node : node?.parentElement
  const block = parent?.closest('.ne-engine[contenteditable="true"] > [id],.page-title')
  if (selection && node && block && page.contains(block)) {
    const path: number[] = []
    while (node && node !== block) {
      path.unshift(Array.prototype.indexOf.call(node.parentNode!.childNodes, node))
      node = node.parentNode
    }
    position.caret = { block: block.id || ':title', offset: selection.focusOffset, path }
  }
  return position
}

function restoreCaret(page: HTMLElement, caret: NonNullable<ReadingPosition['caret']>) {
  if (page instanceof HTMLTextAreaElement) {
    page.focus({ preventScroll: true })
    page.setSelectionRange(caret.offset, caret.offset)
    return
  }
  const root = page.querySelector<HTMLElement>(caret.block === ':title' ? '.page-title' : '#' + CSS.escape(caret.block))
  if (root instanceof HTMLInputElement) {
    root.focus({ preventScroll: true })
    root.setSelectionRange(caret.offset, caret.offset)
    return
  }
  if (!root || !root.isContentEditable) return
  let node: Node = root
  for (const index of caret.path) {
    if (!node.childNodes[index]) return
    node = node.childNodes[index]
  }
  const limit = node.nodeType === Node.TEXT_NODE ? node.textContent!.length : node.childNodes.length
  window.getSelection()?.collapse(node, Math.min(caret.offset, limit))
}

// Markdown is converted asynchronously. Wait for its actual content before
// applying a position and stop immediately on user input or another navigation.
export function restorePosition(position?: ReadingPosition, locate?: NoteLocation) {
  let frame = 0
  let marking: (() => void) | undefined
  const deadline = performance.now() + 5000
  const stopWaiting = () => {
    cancelAnimationFrame(frame)
    window.removeEventListener('wheel', stopWaiting, true)
    window.removeEventListener('pointerdown', stopWaiting, true)
    window.removeEventListener('keydown', stopWaiting, true)
  }
  function check() {
    const page = visiblePage()
    if (!page || !(page instanceof HTMLTextAreaElement || page.querySelector('.ne-engine, .markdown-body:not(:empty)'))) {
      if (performance.now() < deadline) frame = requestAnimationFrame(check)
      else stopWaiting()
      return
    }
    stopWaiting()
    if (locate?.query !== undefined || locate?.image) {
      marking = markSearch({ ...locate, term: locate.query ?? '' }, page)
    } else if (locate?.heading || locate?.blockId) {
      const id = locate.blockId || locate.heading!
      const heading = page.querySelector('#' + CSS.escape(id)) ??
        Array.from(page.querySelectorAll('h1,h2,h3,h4,h5,h6,ne-h1,ne-h2,ne-h3,ne-h4,ne-h5,ne-h6'))
          .find((item) => item.textContent?.trim() === id)
      heading?.scrollIntoView({ block: 'start' })
    } else if (position) {
      page.scrollTop = position.top
      page.scrollLeft = position.left
      if (position.anchor) {
        const anchor = page.querySelector('#' + CSS.escape(position.anchor))
        if (anchor) page.scrollTop += anchor.getBoundingClientRect().top - page.getBoundingClientRect().top - (position.delta || 0)
      }
      if (position.caret) restoreCaret(page, position.caret)
    }
  }
  window.addEventListener('wheel', stopWaiting, true)
  window.addEventListener('pointerdown', stopWaiting, true)
  window.addEventListener('keydown', stopWaiting, true)
  frame = requestAnimationFrame(check)
  return () => {
    stopWaiting()
    marking?.()
  }
}

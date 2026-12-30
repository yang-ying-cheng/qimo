import type { SearchMatch } from './search'
import './searchLocation.css'

let dismiss: (() => void) | undefined
type Match = { node: Text; start: number; end: Text; stop: number } | number | HTMLElement

// Look across formatting spans in one paragraph, never across block boundaries.
// Store text offsets only. A live Range per hit slows down subsequent edits.
function findMatches(root: HTMLElement, value: string, image?: string): Match[] {
  const matches: Match[] = []
  const needle = value.toLowerCase()
  if (image) {
    for (const img of root.querySelectorAll('img')) {
      try {
        const path = decodeURIComponent(new URL(img.src).pathname)
        if (path === '/images/' + image || path.split('/').slice(2).join('/') === image) matches.push(img)
      } catch {}
    }
    if (matches.length) return matches
  }
  if (!needle) return matches
  if (root instanceof HTMLTextAreaElement) {
    const text = root.value.toLowerCase()
    for (let i = text.indexOf(needle); i >= 0; i = text.indexOf(needle, i + needle.length)) matches.push(i)
    return matches
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  let block: Element | null = null
  const spans: { node: Text; start: number }[] = []
  let text = ''
  function flush() {
    const lower = text.toLowerCase()
    let first = 0
    let last = 0
    for (let i = lower.indexOf(needle); i >= 0; i = lower.indexOf(needle, i + needle.length)) {
      while (first + 1 < spans.length && spans[first + 1].start <= i) first++
      while (last + 1 < spans.length && spans[last + 1].start < i + needle.length) last++
      matches.push({
        node: spans[first].node, start: i - spans[first].start,
        end: spans[last].node, stop: i + needle.length - spans[last].start,
      })
    }
    text = ''
    spans.length = 0
  }
  while (walker.nextNode()) {
    const node = walker.currentNode as Text
    if (!node.length || !node.parentElement || node.parentElement.closest('[hidden],script,style,button,[aria-hidden="true"]')) continue
    const parent = node.parentElement.closest('p,li,td,th,pre,h1,h2,h3,h4,h5,h6,ne-p,ne-li,[ne-role="render-unit"]')
    if (block !== parent) flush()
    spans.push({ node, start: text.length })
    block = parent
    text += node.data
  }
  flush()
  return matches
}

// The overlay never modifies Lake's editable DOM, selection or undo history.
export function markSearch(match: SearchMatch, root: HTMLElement): () => void {
  dismiss?.()
  const floating = document.createElement('div')
  floating.className = 'search-find'
  floating.setAttribute('role', 'search')
  const input = document.createElement('input')
  input.placeholder = '在本文中查找'
  input.setAttribute('aria-label', input.placeholder)
  input.value = match.term
  const count = document.createElement('span')
  count.setAttribute('aria-live', 'polite')
  floating.append(input, count)
  const overlay = document.createElement('div')
  overlay.className = 'search-highlight'
  document.body.append(floating, overlay)

  let results: Match[] = []
  let index = match.occurrence ?? 0
  let rectangle: Range | HTMLElement | undefined
  let frame = 0
  let timer = 0
  let stopped = false

  function draw() {
    frame = 0
    if (!root.isConnected || !root.clientHeight) return close()
    const page = root.getBoundingClientRect()
    floating.style.top = Math.max(10, page.top + 10) + 'px'
    floating.style.right = Math.max(10, window.innerWidth - page.right + 16) + 'px'
    overlay.replaceChildren()
    if (!rectangle) return
    for (const bounds of rectangle.getClientRects()) {
      const top = Math.max(bounds.top, page.top)
      const bottom = Math.min(bounds.bottom, page.bottom)
      if (bottom <= top) continue
      const box = document.createElement('div')
      box.className = rectangle instanceof HTMLElement ? 'picture-hit' : ''
      Object.assign(box.style, { top: top + 'px', left: bounds.left + 'px', width: bounds.width + 'px', height: bottom - top + 'px' })
      overlay.append(box)
    }
  }
  function schedule() {
    if (!frame) frame = requestAnimationFrame(draw)
  }
  function move(by: number) {
    index = results.length ? (index + by + results.length) % results.length : 0
    count.textContent = (results.length ? index + 1 : 0) + ' / ' + results.length
    rectangle = undefined
    const item = results[index]
    if (typeof item === 'number' && root instanceof HTMLTextAreaElement) {
      root.setSelectionRange(item, item + input.value.length)
      const line = root.value.slice(0, item).split('\n').length
      root.scrollTop = line * parseFloat(getComputedStyle(root).lineHeight) - root.clientHeight / 2
      if (document.activeElement !== input) root.focus({ preventScroll: true })
    } else if (item instanceof HTMLElement) {
      rectangle = item
      item.scrollIntoView({ block: 'center' })
    } else if (item && typeof item !== 'number' && root.contains(item.node) && root.contains(item.end)) {
      const range = document.createRange()
      range.setStart(item.node, Math.min(item.node.length, item.start))
      range.setEnd(item.end, Math.min(item.end.length, item.stop))
      rectangle = range
      root.scrollTop += range.getBoundingClientRect().top - root.getBoundingClientRect().top - root.clientHeight / 2
    }
    schedule()
  }
  function search() {
    results = findMatches(root, input.value, input.value === match.term ? match.image : undefined)
    move(0)
  }
  function update() {
    clearTimeout(timer)
    timer = window.setTimeout(search, 120)
  }
  function keydown(event: KeyboardEvent) {
    if (event.isComposing) return
    if (event.key === 'Escape') close()
    else if (event.key === 'Enter' && event.target === input || event.metaKey && event.key.toLowerCase() === 'g') {
      move(event.shiftKey ? -1 : 1)
    } else return
    event.preventDefault()
    event.stopPropagation()
  }
  function button(text: string, title: string, action: () => void) {
    const control = document.createElement('button')
    control.textContent = text
    control.title = title
    control.setAttribute('aria-label', title)
    control.onclick = action
    floating.append(control)
  }
  button('↑', '上一个匹配', () => move(-1))
  button('↓', '下一个匹配', () => move(1))
  button('×', '关闭文内查找', close)
  input.oninput = () => { index = 0; search() }
  floating.addEventListener('keydown', keydown)
  root.addEventListener('keydown', keydown, true)
  root.addEventListener('scroll', schedule, { passive: true })
  root.addEventListener('input', update)
  const resize = new ResizeObserver(schedule)
  resize.observe(root)
  const observer = new MutationObserver(update)
  observer.observe(root, { subtree: true, childList: true, characterData: true })
  function close() {
    if (stopped) return
    stopped = true
    clearTimeout(timer)
    cancelAnimationFrame(frame)
    observer.disconnect()
    resize.disconnect()
    root.removeEventListener('scroll', schedule)
    root.removeEventListener('input', update)
    root.removeEventListener('keydown', keydown, true)
    floating.remove()
    overlay.remove()
    results = []
    rectangle = undefined
    if (dismiss === close) dismiss = undefined
  }
  dismiss = close
  search()
  if (!match.term) input.focus()
  return close
}

import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as HandleEvent,
} from 'react'
import type { Lake } from '../lake'
import type { BlockAction } from '../lakeBlocks'
import { fillTablePreview } from './tablePreview'

export interface BlockHost {
  editor: Lake
  root: HTMLElement
  scroller: HTMLElement
}

interface Anchor {
  id: string
  element: HTMLElement
  table: boolean
  format: string
  highlight: DOMRect
  left: number
  top: number
}

interface Drop {
  target: string
  after: boolean
  rect: DOMRect
}

const unit = '.ne-engine[contenteditable="true"] > [ne-role="render-unit"][id]'

// Probe only the rendered unit under the pointer. A virtual document can
// contain thousands of other blocks that have no corresponding DOM element.
function hit(root: HTMLElement, event: PointerEvent, moving: boolean) {
  const under = (target: EventTarget | null) =>
    target instanceof Element && root.contains(target) ? target.closest<HTMLElement>(unit) : null
  if (!moving) {
    const direct = under(event.target)
    if (direct) return direct
  }
  const bounds = root.getBoundingClientRect()
  if (event.clientX < bounds.left - 50 || event.clientX > bounds.right + 25) return
  const x = Math.min(bounds.right - 1, Math.max(bounds.left + 5, event.clientX))
  for (const gap of moving ? [0, -6, 6, -15, 15] : [0]) {
    const y = event.clientY + gap
    const found = under(document.elementFromPoint(x, y))
    if (!found) continue
    // A focused table's controls extend over the previous paragraph. During
    // a drag prefer the block whose actual row contains the pointer.
    if (moving && !gap && found.matches('ne-table-hole')) {
      const rect = found.getBoundingClientRect()
      if (y < rect.top || y >= rect.bottom) {
        for (const layer of document.elementsFromPoint(x, y)) {
          const block = under(layer)
          if (!block || block === found) continue
          const box = block.getBoundingClientRect()
          if (y >= box.top && y < box.bottom) return block
        }
      }
    }
    return found
  }
  // The empty writing area below a short document is also a drop target.
  if (moving) {
    const last = root.querySelector('.ne-engine')?.lastElementChild
    if (
      last instanceof HTMLElement &&
      last.matches(unit) &&
      event.clientY > last.getBoundingClientRect().bottom
    )
      return last
  }
}

export function useBlockHandle({ root, editor, scroller }: BlockHost) {
  const controls = useRef<HTMLDivElement>(null)
  const preview = useRef<HTMLDivElement>(null)
  const [anchor, setAnchor] = useState<Anchor>()
  const [overGrip, setOverGrip] = useState(false)
  const [opened, setOpened] = useState(false)
  const [dragging, setDragging] = useState(false)
  const [drop, setDrop] = useState<Drop>()
  const press = useRef<PointerEvent>()
  const pointer = useRef<PointerEvent>()
  const frame = useRef(0)

  const reset = useCallback(() => {
    cancelAnimationFrame(frame.current)
    frame.current = 0
    pointer.current = press.current = undefined
    setDrop(undefined)
    setOverGrip(false)
    setAnchor(undefined)
    setDragging(false)
    setOpened(false)
  }, [])

  useLayoutEffect(() => {
    if (!anchor?.table || !(dragging || overGrip || opened)) return
    const state = dragging ? 'block-table-dragging' : 'block-table-hover'
    const { element } = anchor
    element.classList.add(state)
    return () => element.classList.remove(state)
  }, [anchor, dragging, opened, overGrip])

  useLayoutEffect(() => {
    if (!dragging || !anchor?.table || !preview.current) return
    const node = preview.current
    fillTablePreview(node, anchor.element, anchor.highlight.top)
    positionPreview()
    return () => node.replaceChildren()
  }, [anchor, dragging])

  useLayoutEffect(() => {
    let handoff = 0

    function hover(event: PointerEvent) {
      if (handoff) window.clearTimeout(handoff)
      if (opened || press.current || controls.current?.contains(event.target as Node)) return
      // Allow a diagonal trip across the preceding line to the table grip.
      // Pausing on that line still reveals its own block controls.
      if (
        anchor?.table &&
        event.clientY >= anchor.top &&
        event.clientY < anchor.highlight.top &&
        event.clientX >= anchor.left - 4 &&
        event.clientX <= anchor.highlight.right
      ) {
        handoff = window.setTimeout(() => update(event), 140)
        return
      }
      update(event)
    }

    function update(event: PointerEvent) {
      const element =
        !event.buttons && scroller.contains(event.target as Node) && hit(root, event, false)
      if (!element) {
        if (anchor) setAnchor(undefined)
        return
      }
      if (anchor?.element === element) return
      const node = editor.kernel.model.document.getNodeById(element.id)
      if (!node?.isConnected) return reset()
      const rect = element.getBoundingClientRect()
      const bounds = scroller.getBoundingClientRect()
      const line = parseFloat(getComputedStyle(element).lineHeight) || 26
      const heading = /^h[1-6]$/.test(node.nodeName)
      // The first 20 pixels beside a heading belong to Lake's fold arrow.
      const table = element.matches('ne-table-hole')
      const left = Math.max(bounds.left + 1, rect.left - (heading ? 44 : table ? 23 : 26))
      const offset = table ? -39 : (Math.min(line, rect.height) - 24) / 2
      const top = Math.max(bounds.top + 1, rect.top + offset)
      const y = Math.max(bounds.top, rect.top)
      const highlight = new DOMRect(
        rect.left,
        y,
        rect.width,
        Math.min(bounds.bottom, rect.bottom) - y,
      )
      setAnchor({ id: element.id, element, table, format: node.nodeName, highlight, left, top })
    }

    document.addEventListener('pointermove', hover, true)
    return () => {
      window.clearTimeout(handoff)
      document.removeEventListener('pointermove', hover, true)
    }
  }, [root, scroller, editor, opened, anchor, reset])

  useLayoutEffect(() => {
    function outside(event: Event) {
      if (controls.current && !controls.current.contains(event.target as Node)) reset()
    }

    function scroll() {
      if (!pointer.current && controls.current) reset()
    }

    document.addEventListener('pointerdown', outside, true)
    scroller.addEventListener('scroll', scroll, { passive: true })
    window.addEventListener('resize', reset)
    window.addEventListener('blur', reset)
    return () => {
      cancelAnimationFrame(frame.current)
      document.removeEventListener('pointerdown', outside, true)
      scroller.removeEventListener('scroll', scroll)
      window.removeEventListener('resize', reset)
      window.removeEventListener('blur', reset)
    }
  }, [scroller, reset])

  function begin(event: HandleEvent<HTMLButtonElement>) {
    if (event.button !== 0) return
    event.preventDefault()
    if (!anchor || !event.isPrimary || event.ctrlKey) return
    event.currentTarget.setPointerCapture(event.pointerId)
    press.current = event.nativeEvent
  }

  function drag(event: HandleEvent) {
    const start = press.current
    if (!start || event.pointerId !== start.pointerId) return
    if (!pointer.current) {
      if (Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) < 5) return
      setOpened(false)
      setDragging(true)
    }
    pointer.current = event.nativeEvent
    if (!frame.current) frame.current = requestAnimationFrame(track)
  }

  function locate(event: PointerEvent, autoScroll = false) {
    const { top, bottom, left, right } = scroller.getBoundingClientRect()
    const { clientX: x, clientY: y } = event
    if (x < left || x > right || y < top || y > bottom) return

    const speed = Math.max(0, y - bottom + 42) - Math.max(0, top + 42 - y)
    if (autoScroll && speed) {
      const before = scroller.scrollTop
      scroller.scrollTop += Math.sign(speed) * Math.ceil(Math.abs(speed) / 2)
      if (scroller.scrollTop !== before) frame.current = requestAnimationFrame(track)
    }
    const element = hit(root, event, true)
    if (!element || element.id === anchor?.id) return
    const rect = element.getBoundingClientRect()
    return { target: element.id, rect, after: event.clientY >= rect.top + rect.height / 2 }
  }

  function positionPreview() {
    const start = press.current
    const current = pointer.current
    if (!preview.current || !start || !current) return
    const x = current.clientX - start.clientX
    const y = current.clientY - start.clientY
    preview.current.style.transform = `translate3d(${x}px, ${y}px, 0)`
  }

  function track() {
    frame.current = 0
    positionPreview()
    if (pointer.current) setDrop(locate(pointer.current, true))
  }

  function finish(event: HandleEvent, move: (action: BlockAction) => void) {
    if (!press.current || event.pointerId !== press.current.pointerId) return
    press.current = undefined
    if (!pointer.current) return
    const destination = locate(event.nativeEvent)
    if (destination) move({ type: 'move', target: destination.target, after: destination.after })
    reset()
  }

  return {
    controls,
    preview,
    anchor,
    setOverGrip,
    opened,
    setOpened,
    dragging,
    drop,
    begin,
    drag,
    finish,
    reset,
  }
}

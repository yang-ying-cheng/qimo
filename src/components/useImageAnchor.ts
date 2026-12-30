import { useCallback, useLayoutEffect, useRef, useState } from 'react'

interface Anchor {
  card: HTMLElement
  scroller: HTMLElement
  active: boolean
  onClose(): void
}

// Observe only the current image, including when Lake resizes it with its corner handles.
export function useImageAnchor(
  { card, scroller, active, onClose }: Anchor,
  menu: string | undefined,
  dismiss: () => void,
  commit: () => void,
) {
  const controls = useRef<HTMLDivElement>(null)
  const toolbar = useRef<HTMLDivElement>(null)
  const quick = useRef<HTMLDivElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  const trigger = useRef<HTMLElement>()
  const [hovering, setHovering] = useState(true)
  const frame = useRef(0)
  const actions = useRef({ active, onClose, dismiss, commit })

  // Keep native document listeners stable while the popup draft changes.
  useLayoutEffect(() => {
    actions.current = { active, onClose, dismiss, commit }
  })

  const place = useCallback(() => {
    if (!card.isConnected || !scroller.contains(card)) return actions.current.onClose()
    const rect = (card.querySelector('.ne-image-box') || card).getBoundingClientRect()
    const view = scroller.getBoundingClientRect()
    if (rect.bottom <= view.top || rect.top >= view.bottom || !rect.width)
      return actions.current.onClose()
    const clamp = (left: number, width: number) =>
      Math.max(6, Math.min(view.right - width - 6, Math.max(left, view.left + 6)))
    const bar = toolbar.current
    let top = view.top + 4
    if (bar) {
      const { offsetHeight: height, offsetWidth: width } = bar
      bar.style.left = clamp(rect.left + (rect.width - width) / 2, width) + 'px'
      bar.style.top = Math.max(top, rect.top - height - 4) + 'px'
      top += height + 4
    }
    const buttons = quick.current
    if (buttons) {
      const { offsetHeight: height, offsetWidth: width } = buttons
      const small = rect.width < width + 24 || rect.height < height + 24
      buttons.style.left = clamp(rect.right - width - (small ? 0 : 9), width) + 'px'
      buttons.style.top =
        Math.min(view.bottom - height - 5, Math.max(top, small ? rect.bottom + 6 : rect.top + 9)) +
        'px'
    }
    const popup = panel.current
    if (popup && trigger.current) {
      const target = trigger.current.getBoundingClientRect()
      const { offsetWidth: width, offsetHeight: height } = popup
      const x = quick.current?.contains(trigger.current) ? target.right - width : target.left
      popup.style.left = clamp(x, width) + 'px'
      const y =
        target.bottom + 4 + height <= view.bottom ? target.bottom + 4 : target.top - height - 4
      popup.style.top = Math.max(view.top + 5, y) + 'px'
    }
    if (controls.current) controls.current.style.visibility = 'visible'
  }, [card, scroller])

  const schedule = useCallback(() => {
    if (frame.current) return
    frame.current = requestAnimationFrame(() => {
      frame.current = 0
      place()
    })
  }, [place])

  useLayoutEffect(() => {
    const observer = new ResizeObserver(schedule)
    for (const element of [card, scroller, toolbar.current, panel.current, quick.current]) {
      if (element) observer.observe(element)
    }
    place()
    return () => observer.disconnect()
  }, [card, scroller, active, menu, place, schedule])

  useLayoutEffect(() => {
    function outside(event: Event) {
      const node = event.target as Node
      const { active, onClose, dismiss, commit } = actions.current
      if (event.type === 'pointerover')
        setHovering(card.contains(node) || !!quick.current?.contains(node))
      if (event.type === 'pointerdown' && panel.current && !panel.current.contains(node)) commit()
      if (controls.current?.contains(node)) return
      if (card.contains(node)) {
        if (event.type === 'pointerdown') dismiss()
      } else if (event.type === 'pointerdown' || (!active && !panel.current)) onClose()
    }

    function key(event: KeyboardEvent) {
      if (event.isComposing || controls.current?.querySelector('dialog[open]')) return
      const inControls = controls.current?.contains(event.target as Node)
      if (!inControls && !scroller.contains(event.target as Node)) return
      if (event.key === 'Escape') {
        if (panel.current) actions.current.dismiss()
        else actions.current.onClose()
        event.stopPropagation()
      } else if (!inControls && !event.metaKey && !event.ctrlKey && !event.altKey) {
        actions.current.onClose()
      }
    }

    scroller.addEventListener('scroll', schedule, { passive: true, capture: true })
    window.addEventListener('resize', schedule)
    document.addEventListener('pointerdown', outside, true)
    document.addEventListener('pointerover', outside, true)
    document.addEventListener('keydown', key, true)
    return () => {
      cancelAnimationFrame(frame.current)
      frame.current = 0
      scroller.removeEventListener('scroll', schedule, true)
      window.removeEventListener('resize', schedule)
      document.removeEventListener('pointerdown', outside, true)
      document.removeEventListener('pointerover', outside, true)
      document.removeEventListener('keydown', key, true)
    }
  }, [card, scroller, schedule])
  return { controls, toolbar, quick, panel, hovering, trigger, schedule }
}

import { useCallback, useLayoutEffect, useRef, useState } from 'react'
import type { KeyboardEvent, MouseEvent } from 'react'

type Menu<T> = { item: T | null; trigger: HTMLElement }

// Anchor outside the scrolling list so even its last row can show a full menu.
export function useLibraryMenu<T extends { id: number | string }>(enabled: boolean) {
  const popup = useRef<HTMLDivElement>(null)
  const [menu, setMenu] = useState<Menu<T>>()
  const closeMenu = useCallback(() => setMenu(undefined), [])

  const toggleMenu = useCallback(
    (event: MouseEvent<HTMLElement>, item: T | null) => {
      const trigger = event.currentTarget
      const secondary = event.type === 'contextmenu' || event.ctrlKey
      if (secondary) event.preventDefault()
      if (!enabled) return

      setMenu((previous) =>
        !secondary && previous && previous.item?.id === item?.id ? undefined : { item, trigger },
      )
    },
    [enabled],
  )

  useLayoutEffect(() => {
    const el = popup.current
    if (!menu || !el) return
    const { trigger } = menu
    if (!enabled || !trigger.isConnected) {
      closeMenu()
      return
    }

    const bounds = el.parentElement!.getBoundingClientRect()
    const anchor = trigger.getBoundingClientRect()
    const below = anchor.bottom - bounds.top + 4
    const above = anchor.top - bounds.top - el.offsetHeight - 4
    const limit = bounds.height - el.offsetHeight - 6
    el.style.top = Math.max(6, below <= limit ? below : above >= 6 ? above : limit) + 'px'
    el.querySelector<HTMLButtonElement>('button:enabled')?.focus({ preventScroll: true })

    const closeOutside = (event: Event) => {
      const target = event.target as Node
      if (!el.contains(target) && !trigger.contains(target)) closeMenu()
    }
    document.addEventListener('pointerdown', closeOutside)
    document.addEventListener('focusin', closeOutside)
    window.addEventListener('resize', closeMenu)
    return () => {
      document.removeEventListener('pointerdown', closeOutside)
      document.removeEventListener('focusin', closeOutside)
      window.removeEventListener('resize', closeMenu)
    }
  }, [menu, enabled, closeMenu])

  function handleKey(event: KeyboardEvent) {
    if (!menu) return
    if (event.key === 'Escape') {
      closeMenu()
      menu.trigger.focus({ preventScroll: true })
      return
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
    event.preventDefault()
    const level = (event.target as HTMLElement).closest('.popup') ?? popup.current!
    const buttons = Array.from(level.querySelectorAll<HTMLButtonElement>('button:enabled'))
      .filter((button) => button.closest('.popup') === level)
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement)
    const step = event.key === 'ArrowDown' ? 1 : -1
    buttons[(index + step + buttons.length) % buttons.length]?.focus()
  }

  return { popup, menu, toggleMenu, closeMenu, handleKey }
}

import { useLayoutEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { appCommand, byKey, chord, recording, syncMenu } from './shortcuts'
import { pageUrl } from './pageLinks'
import type { Theme } from './types'

export function useWindow(
  command: (id: string) => void,
  close: (destroy: () => Promise<void>) => void,
  notify: (reason: unknown) => void,
  progress: (message: string) => void,
  previewing: boolean,
) {
  const [theme, setTheme] = useState<Theme>(
    () => (localStorage.getItem('theme') as Theme) || 'system',
  )
  const [outline, setOutline] = useState(() => localStorage.getItem('outline') === 'true')
  const [sidebar, setSidebar] = useState(true)
  const canEdit = useRef(previewing)
  const latest = useRef(command)
  useLayoutEffect(() => {
    latest.current = command
    canEdit.current = previewing
  })

  useLayoutEffect(() => {
    const system = matchMedia('(prefers-color-scheme: dark)')
    function applyTheme() {
      const dark = theme === 'system' ? system.matches : theme === 'dark'
      document.documentElement.dataset.theme = dark ? 'dark' : 'light'
    }

    localStorage.setItem('theme', theme)
    applyTheme()
    system.addEventListener('change', applyTheme)
    if (isTauri())
      void getCurrentWindow()
        .setTheme(theme === 'system' ? null : theme)
        .catch(notify)
    return () => system.removeEventListener('change', applyTheme)
  }, [theme, notify])

  useLayoutEffect(() => {
    localStorage.setItem('outline', String(outline))
  }, [outline])

  useLayoutEffect(() => {
    const command = (id: string) => latest.current(id)
    function keydown(event: KeyboardEvent) {
      if (event.isComposing || event.keyCode === 229) return
      if (recording) {
        event.preventDefault()
        event.stopImmediatePropagation()
        if (!event.repeat) recording(event)
        return
      }
      if (event.key === 'Escape') {
        command('escape')
        return
      }
      const bare = !event.metaKey && !event.ctrlKey
      if (bare && !canEdit.current) return
      const key = chord(event, bare)
      // Lake owns its search panel and custom key bindings in rich-text editing.
      const find = (canEdit.current || event.target instanceof HTMLTextAreaElement) &&
        ((key === 'Cmd+KeyF' && !byKey.has(key)) || byKey.get(key)?.id === 'openSearchPanel')
      const id = find ? 'find-note' : appCommand(key)
      if (!id) return
      if (id === 'edit-document') {
        const field = event.target
        if (!canEdit.current) return
        if (field instanceof HTMLElement &&
          (field.isContentEditable || field.closest('input, textarea, select, [role="textbox"]')))
          return
      }
      event.preventDefault()
      event.stopPropagation()
      if (!event.repeat) command(id)
    }

    window.addEventListener('keydown', keydown, true)
    const cleanup = [() => window.removeEventListener('keydown', keydown, true)]
    let active = true
    function bind(promise: Promise<() => void>) {
      promise
        .then((stop) => {
          if (active) cleanup.push(stop)
          else stop()
        })
        .catch(notify)
    }
    if (isTauri()) {
      void syncMenu().catch(notify)
      const win = getCurrentWindow()
      bind(
        win.onCloseRequested((event) => {
          event.preventDefault()
          close(() => win.destroy())
        }),
      )
      bind(
        listen<string>('qimo-menu', (event) => {
          if (!recording) command(event.payload)
        }),
      )
      bind(listen<string>('qimo-transfer', (event) => progress(event.payload)))
      bind(
        listen<string>('qimo-page-url', ({ payload }) => {
          if (pageUrl.get()) pageUrl.set(payload)
        }),
      )
      bind(
        listen<string>('qimo-page-error', ({ payload }) => {
          pageUrl.set('')
          notify(payload)
        }),
      )
    }
    return () => {
      active = false
      cleanup.forEach((stop) => stop())
    }
  }, [close, progress, notify])
  return { theme, setTheme, outline, setOutline, sidebar, setSidebar }
}

import { onMounted, onUnmounted, ref, watch } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { appCommand, chord, recording, syncMenu } from './shortcuts'
import type { Theme } from './types'

export function useWindow(
  command: (id: string) => void,
  close: (destroy: () => Promise<void>) => void,
  notify: (reason: unknown) => void,
  progress: (message: string) => void,
) {
  const system = matchMedia('(prefers-color-scheme: dark)')
  const theme = ref<Theme>((localStorage.getItem('theme') as Theme) || 'system')
  const outline = ref(localStorage.getItem('outline') === 'true')
  const sidebar = ref(true)
  const cleanup: (() => void)[] = []

  function applyTheme() {
    const dark = theme.value === 'system' ? system.matches : theme.value === 'dark'
    document.documentElement.dataset.theme = dark ? 'dark' : 'light'
  }

  watch(
    theme,
    (value) => {
      localStorage.setItem('theme', value)
      applyTheme()
      if (isTauri())
        void getCurrentWindow()
          .setTheme(value === 'system' ? null : value)
          .catch(notify)
    },
    { immediate: true },
  )
  watch(outline, (value) => localStorage.setItem('outline', String(value)))

  function keydown(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229) return
    if (recording.value) {
      event.preventDefault()
      event.stopImmediatePropagation()
      if (!event.repeat) recording.value(event)
      return
    }
    if (event.key === 'Escape') {
      command('escape')
      return
    }
    if (!event.metaKey && !event.ctrlKey) return
    const id = appCommand(chord(event))
    if (!id) return
    event.preventDefault()
    event.stopPropagation()
    if (!event.repeat) command(id)
  }

  onMounted(() => {
    window.addEventListener('keydown', keydown, true)
    system.addEventListener('change', applyTheme)
    if (!isTauri()) return
    void syncMenu().catch(notify)
    const win = getCurrentWindow()
    win
      .onCloseRequested((event) => {
        event.preventDefault()
        close(() => win.destroy())
      })
      .then((stop) => cleanup.push(stop))
      .catch(notify)
    listen<string>('qimo-menu', (event) => {
      if (!recording.value) command(event.payload)
    })
      .then((stop) => cleanup.push(stop))
      .catch(notify)
    listen<string>('qimo-transfer', (event) => progress(event.payload))
      .then((stop) => cleanup.push(stop))
      .catch(notify)
  })

  onUnmounted(() => {
    cleanup.forEach((stop) => stop())
    window.removeEventListener('keydown', keydown, true)
    system.removeEventListener('change', applyTheme)
  })
  return { theme, outline, sidebar }
}

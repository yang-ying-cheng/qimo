import { watch } from 'vue'
import type { Lake } from './lake'
import { bindings, byKey, chord, hint, shortcuts } from './shortcuts'

// These Lake defaults already belong to the application or macOS.
const original: Record<string, string> = {
  link: 'Cmd+KeyK',
  alignmentLeft: 'Cmd+Shift+KeyL',
  bgColor: 'Cmd+Alt+KeyH',
}
const lakeDefaults = new Map(
  shortcuts
    .filter((item) => item.key && !item.fixed && item.group !== '应用')
    .map((item) => [original[item.id] ?? item.key, item.id]),
)
lakeDefaults.set('Cmd+KeyS', 'save')

function insertImage(root: HTMLElement, editor: Lake) {
  const input = document.createElement('input')
  input.type = 'file'
  input.accept = 'image/*'
  input.multiple = true
  input.onchange = () => {
    if (!root.isConnected || root.closest('[inert]') || !input.files?.length) return
    editor.emitPluginEvent('insertCardByUI', {
      name: 'image',
      item: { type: 'FileItem', name: 'image' },
      args: [Array.from(input.files)],
    })
  }
  input.click()
}

export function bindLakeShortcuts(
  root: HTMLElement,
  editor: Lake,
  virtual: boolean,
  report: (message: string) => void,
) {
  function keydown(event: KeyboardEvent) {
    if ((!event.metaKey && !event.ctrlKey) || event.isComposing || event.keyCode === 229) return
    if (
      !(event.target instanceof HTMLElement) ||
      !event.target.matches('.ne-engine[contenteditable=true]') ||
      root.closest('[inert]')
    )
      return

    const key = chord(event)
    const item = byKey.value.get(key)
    let native = lakeDefaults.get(key)
    // Lake changes the native search key for virtual documents. Keep Cmd+F
    // available alongside the displayed shortcut until search is rebound.
    if (virtual && key === 'Cmd+KeyF') {
      if (!item && bindings.value.openSearchPanel === 'Cmd+Shift+KeyF') return
      native = 'openSearchPanel'
    }
    if (virtual && key === 'Cmd+Shift+KeyF') native = undefined
    if (item?.fixed || item?.id === native) return

    // Stop a previous binding even when it has just been cleared. Let Lake handle
    // unchanged shortcuts itself, including selection and table-specific logic.
    event.preventDefault()
    event.stopImmediatePropagation()
    if (!item || event.repeat) return
    const { id } = item
    try {
      if (id === 'image') insertImage(root, editor)
      else if (['table', 'math', 'codeblock'].includes(id)) {
        editor.emitPluginEvent('insertCardByUI:' + id, { name: id, args: [] })
      } else if (['info', 'success', 'warning', 'danger', 'tips'].includes(id)) {
        editor.execCommand('alert', id)
      } else {
        const service = editor.renderer?.getService(
          window.Doc.Plugins.HotKey.IHotKeyRendererService.ID,
        )
        service?.triggerHotKey(id)
      }
    } catch (reason) {
      report(String(reason))
    }
  }
  root.addEventListener('keydown', keydown, true)
  return () => root.removeEventListener('keydown', keydown, true)
}

declare global {
  interface Window {
    React: {
      createElement(component: (props: { id: string }) => string, props: { id: string }): unknown
      useSyncExternalStore(
        subscribe: (notify: () => void) => () => void,
        read: () => string,
      ): string
    }
  }
}

// Lake caches toolbar labels when each button mounts. A live label keeps
// the cached editors and their undo histories intact when a shortcut changes.
function subscribe(notify: () => void) {
  return watch(bindings, notify)
}

function ShortcutHint({ id }: { id: string }) {
  return window.React.useSyncExternalStore(subscribe, () => hint(id))
}

let registered = false
export function registerShortcutHints() {
  if (registered) return
  const descriptor = window.Doc.Plugins.Toolbar.ToolbarUIDescriptor
  const original = descriptor.getTooltip
  descriptor.getTooltip = function (editor, title, name) {
    const tip = original.call(this, editor, title, name)
    if (tip?.length !== 2 || !Object.hasOwn(bindings.value, name)) return tip
    return [tip[0], window.React.createElement(ShortcutHint, { id: name })]
  }
  registered = true
}

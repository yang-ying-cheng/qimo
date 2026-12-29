import { bindLakeShortcuts, registerShortcutHints } from './lakeShortcuts'
import { invoke } from '@tauri-apps/api/core'
import {
  createImageBridge,
  localImage,
  type FailedImage,
  type ImageEvent,
  type ImageValue,
} from './lakeImages'

interface LakeNode {
  id: string
  nodeName: string
  offset: number
  data?: string
  isConnected: boolean
  children?: LakeNode[]
  attrs: { value: ImageValue }
}

interface LakeDocument {
  rootNode: LakeNode
  getNodeById(id: string): LakeNode | undefined
  getNodesByName(name: string): LakeNode[]
}

type Command = (command: string, ...args: unknown[]) => unknown

export interface Lake {
  kernel: {
    model: { document: LakeDocument; editing: { requestFlush(): void } }
    execCommand: Command
  }
  renderer?: {
    scrollByNodeId(id: string): void
    getService(id: object): { triggerHotKey(name: string): void }
  }
  emitPluginEvent(event: string, data: object): void
  theme: { setActiveTheme(name: 'dark-mode' | 'default'): void }
  getService(id: object):
    | {
        getImageUploadData(task: object): Omit<ImageEvent, 'id'> | null
      }
    | undefined
  setDocument(type: 'text/lake' | 'text/html', data: string): void
  getDocument(
    type: 'text/lake' | 'text/html' | 'text/plain',
    options?: { includeMeta: boolean },
  ): string
  on(type: 'contentchange', listener: () => void): void
  on(type: 'visitLink', listener: (url: string) => void): void
  on(type: 'imageUpload', listener: (image: ImageEvent) => void): void
  on(type: 'previewImgs', listener: (images: { src: string }[], index: number) => void): void
  canGetDocument?(): boolean
  execCommand: Command
  destroy(): void
}

type Factory = (container: HTMLElement, options: Record<string, unknown>) => Lake

interface CodeBlock {
  view: { dom: HTMLElement }
  eventHandlers: object | null
  off(name: string, listener: unknown): void
}

declare global {
  interface Window {
    CodeMirror?: { default: { Instances: CodeBlock[] } }
    Doc: {
      Plugins: {
        Image: { IImageEditorService: { ID: object } }
        HotKey: { IHotKeyRendererService: { ID: object } }
        Toolbar: {
          ToolbarUIDescriptor: {
            getTooltip(editor: unknown, title: string, name: string): unknown[]
          }
        }
      }
      createOpenEditor: Factory
      createOpenViewer: Factory
      NodeUtil: { getHeadingNodes(root: LakeNode): LakeNode[] }
      FrameworkUtils: { URLUtil: { sanitizeImageSrc(src: string): string }; uuid(): string }
      FrameworkInfra: {
        BaseTask: {
          new (): { emit(event: string, data?: unknown): void }
          EVENT_START: string
          EVENT_SUCCESS: string
          EVENT_ERROR: string
        }
      }
    }
  }
}

export interface Heading {
  id: string
  title: string
  level: number
  offset: number
}

function headingText(node: LakeNode): string {
  return node.data ?? node.children?.map(headingText).join('') ?? ''
}

export function readHeadings(instance: Lake): Heading[] {
  const headings = window.Doc.NodeUtil.getHeadingNodes(instance.kernel.model.document.rootNode)
  return headings
    .map((node) => ({
      id: node.id,
      title: headingText(node).trim(),
      level: Number(node.nodeName.slice(-1)),
      offset: node.offset,
    }))
    .filter((item) => item.title)
}

export const MAX_CACHED_CHARS = 512 * 1024

function simpleText(content: string) {
  return (
    content.length <= MAX_CACHED_CHARS && !/<(?:card|table|pre|img|video|audio)\b/i.test(content)
  )
}

// A single Lake document always owns the selection, clipboard and undo history. Only the
// visible DOM is virtualized. The full model is also used by the outline, search and save.
function largeDocument(content: string) {
  if (content.length >= 2 * 1024 * 1024) return true
  let blocks = 0
  let images = 0
  for (const match of content.matchAll(/<(?:p|h[1-6]|li|table|card)\b|name="image"/g)) {
    if (match[0] === 'name="image"') images++
    else blocks++
    if (blocks >= 120 || images >= 100) return true
  }
  return false
}

// Lake 1.71 filters unknown schemes before setting <img src>. Extend only that image
// hook, for the exact local route. Link validation and the bundled runtime stay intact.
function registerImageScheme() {
  const urls = window.Doc.FrameworkUtils.URLUtil
  if (urls.sanitizeImageSrc('qimo://localhost/images/1')) return
  const sanitize = urls.sanitizeImageSrc.bind(urls)
  urls.sanitizeImageSrc = (src) => (localImage.test(src) ? src : sanitize(src))
}

export function mountLake(
  root: HTMLElement,
  toolbar: HTMLElement,
  scroller: HTMLElement,
  content: string,
  reading: boolean,
  report: (error: string) => void,
  failed: (images: FailedImage[]) => void,
) {
  registerImageScheme()
  registerShortcutHints()
  const images = createImageBridge(report, failed)
  const large = largeDocument(content)
  const virtual = !reading && large
  const tiled = reading && large
  const create = reading ? window.Doc.createOpenViewer : window.Doc.createOpenEditor
  const instance = create(root, {
    scrollNode: () => scroller,
    toolbar: { container: () => toolbar },
    typography: 'classic',
    defaultFontsize: 16,
    placeholder: '输入正文，或按 / 插入内容',
    darkMode: true,
    virtualRendering: virtual,
    tileRendering: tiled,
    cardLazyInit: tiled,
    clipboard: { payloadPreprocessors: [images.clipboard] },
    image: {
      lazyLoad: true,
      supportImgOCR: false,
      createUploadTask: images.createUploadTask,
      excludeCapturePatterns: [localImage],
      useOriginSrc: (src: string) => localImage.test(src),
    },
    video: {
      createUploadPromise: async () => {
        report('本地版暂不支持视频上传')
        throw new Error('不支持视频上传')
      },
    },
  })

  function syncTheme() {
    const dark = document.documentElement.dataset.theme === 'dark'
    instance.theme.setActiveTheme(dark ? 'dark-mode' : 'default')
  }

  const unbind = reading ? undefined : bindLakeShortcuts(root, instance, virtual, report)
  const themeObserver = new MutationObserver(syncTheme)
  let click: MouseEvent | undefined
  function captureClick(event: MouseEvent) {
    click =
      root.isConnected && !root.closest('[inert]') && event.isTrusted && event.button === 0
        ? event
        : undefined
  }

  function visitLink(url: string) {
    // Only a Lake event emitted synchronously during a real user click may leave the WebView.
    if (!click || click.eventPhase === Event.NONE) return
    click = undefined
    if (!/^https?:\/\//i.test(url)) return
    invoke('open_url', { url }).catch((error) => report(String(error)))
  }

  function destroy() {
    unbind?.()
    themeObserver.disconnect()
    document.removeEventListener('click', captureClick, true)
    images.dispose()

    // Lake 1.71 disposes CodeMirror before asking it to unregister the card listeners.
    // The adapter has already removed them and nulled its event table by then. Keep
    // that late off() idempotent only on the retiring document's own code blocks.
    for (const block of window.CodeMirror?.default.Instances ?? []) {
      if (!root.contains(block.view.dom)) continue
      const off = block.off
      block.off = function (name, listener) {
        if (this.eventHandlers !== null) off.call(this, name, listener)
      }
    }
    instance.destroy()
  }

  try {
    syncTheme()
    themeObserver.observe(document.documentElement, { attributeFilter: ['data-theme'] })
    document.addEventListener('click', captureClick, true)
    instance.on('visitLink', visitLink)
    if (!reading) images.attach(instance)
    instance.setDocument('text/lake', content || '<p></p>')
  } catch (error) {
    destroy()
    throw error
  }

  async function snapshot() {
    if (!reading) await images.waitForImages()
    try {
      const content = instance.getDocument('text/lake', { includeMeta: true })
      const plainText = instance.getDocument('text/plain').trim()
      return { content, plainText }
    } finally {
      // End Lake 1.71's silent serialization transaction before the next keystroke.
      if (!reading) instance.kernel.model.editing.requestFlush()
    }
  }

  // Only a plain, untouched document can be replaced in place. Cards may have
  // pending callbacks or third-party views, and require the full destroy path.
  const reusableText = !reading && simpleText(content)
  function acceptsText(next: string) {
    return reusableText && simpleText(next) && largeDocument(next) === virtual
  }

  return { instance, images, snapshot, destroy, virtual, tiled, acceptsText }
}

import { attachmentBridge } from './lakeAttachments'
import { bindLakeShortcuts, registerShortcutHints } from './lakeShortcuts'
import { linkResolvers, modeFor } from './references'
import type { OpenMode } from './note'
import { visitPage } from './pageLinks'
import { scheduleReadingImages, type ImageObserver } from './readingImages'
import {
  createImageBridge,
  folderImage,
  localImage,
  type ImageFolder,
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
  attrs: { value: ImageValue; src?: string; href?: string; checked?: boolean }
}

interface LinkJob {
  getSelection(): { firstRange: { end: { node: LakeNode; offset: number } } }
  newPosition(node: LakeNode, offset: number): object
  newRange(start: object, end: object): object
  setSelection(ranges: object[]): void
}

interface LakeDocument {
  rootNode: LakeNode
  getNodeById(id: string): LakeNode | undefined
  getNodesByName(name: string): LakeNode[]
}

type Command = (command: string, ...args: unknown[]) => unknown

export interface Lake {
  registry?: {
    getCardClass(name: 'image'): { pluginInstance: { intersectionObserver?: ImageObserver } } | null
  }
  kernel: {
    model: { document: LakeDocument; editing: { newJob(): LinkJob; commitJob(job: LinkJob): void } }
    execCommand: Command
  }
  renderer?: {
    emitPluginEvent(name: string, value: unknown): void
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

declare global {
  interface Window {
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
  urls.sanitizeImageSrc = (src) =>
    localImage.test(src) || folderImage.test(src) ? src : sanitize(src)
}

// WKWebView keeps marked text in the DOM until the IME commits it to Lake.
// Wait through the final input event, even if the user starts another word.
function trackComposition(scroller: HTMLElement) {
  let pending: Promise<void> | undefined
  let caption: Promise<void> | undefined
  let finish: (() => void) | undefined
  let target: EventTarget | null = null
  let timer = 0

  function start(event: CompositionEvent) {
    window.clearTimeout(timer)
    target = event.target
    pending ??= new Promise<void>((resolve) => {
      finish = resolve
    })
  }

  function settle() {
    window.clearTimeout(timer)
    target = null
    pending = undefined
    finish?.()
    finish = undefined
  }

  function end(event: Event) {
    if (event.target !== target) return
    window.clearTimeout(timer)
    timer = window.setTimeout(settle, 0)
  }

  function blur(event: FocusEvent) {
    end(event)
    if (!(event.target instanceof Element) || !event.target.matches('.ne-image-title-content'))
      return
    // Lake commits a caption in a zero-delay task after blur. Queue ours after
    // the target listener, even if a sidebar click starts navigation immediately.
    const commit = Promise.resolve().then(
      () => new Promise<void>((resolve) => window.setTimeout(resolve, 0)),
    )
    caption = commit
    void commit.then(() => {
      if (caption === commit) caption = undefined
    })
  }

  function pendingInput(drain = false) {
    const field = document.activeElement
    if (
      drain &&
      !pending &&
      field instanceof HTMLElement &&
      field.matches('.ne-image-title-content') &&
      scroller.contains(field)
    ) {
      field.blur()
    }
    return pending ?? caption
  }

  scroller.addEventListener('compositionstart', start, true)
  scroller.addEventListener('compositionend', end, true)
  scroller.addEventListener('blur', blur, true)
  return {
    pendingInput,
    dispose() {
      scroller.removeEventListener('compositionstart', start, true)
      scroller.removeEventListener('compositionend', end, true)
      scroller.removeEventListener('blur', blur, true)
      settle()
    },
  }
}

export function mountLake(
  root: HTMLElement,
  toolbar: HTMLElement,
  scroller: HTMLElement,
  content: string,
  reading: boolean,
  report: (error: string) => void,
  failed: (images: FailedImage[]) => void,
  folder?: ImageFolder,
  onMarkdownLink?: (url: string, mode: OpenMode) => void,
  markdownLinks?: Record<string, string>,
) {
  registerImageScheme()
  registerShortcutHints()
  // Keep only IDs from this live undo history. Never pin bytes or previous snapshots.
  const undoMedia = new Set<string>()
  function rememberMedia(text: string) {
    if (reading || folder || !text.includes('qimo')) return
    const images = /qimo(?::\/\/|%3A%2F%2F)localhost(?:\/|%2F)images(?:\/|%2F)(\d+)/gi
    const files = /qimo(?:\.|%2E)invalid(?:\/|%2F)attachments(?:\/|%2F)([a-f0-9]{64})/gi
    for (const pattern of [images, files]) {
      for (const match of text.matchAll(pattern)) undoMedia.add(match[1])
    }
  }
  rememberMedia(content)
  const files = attachmentBridge(report, rememberMedia, folder)
  const images = createImageBridge(report, failed, folder, files.pending, rememberMedia)
  const allowed = folder ? folderImage : localImage
  const large = largeDocument(content)
  const virtual = !reading && large
  const tiled = reading && large
  const create = reading ? window.Doc.createOpenViewer : window.Doc.createOpenEditor
  const instance = create(root, {
    // Route viewer links through the app once, without Lake's default window.open.
    ...(reading && { envAdapter: { openLink: () => {} } }),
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
      ...(!reading && { innerButtonWidgets: [] }),
      // Recognition runs on demand in the local Vision worker, outside Lake's OCR overlay.
      supportImgOCR: false,
      createUploadTask: images.createUploadTask,
      excludeCapturePatterns: [allowed],
      useOriginSrc: (src: string) => allowed.test(src),
    },
    file: {
      createUploadPromise: files.createUploadPromise,
      hideEmbedButton: true,
      canPreview: () => false,
      onViewerInlineFileClick: (_: MouseEvent, card: { cardData: { getSrc(): string } }) => {
        const src = card.cardData.getSrc()
        if (src?.startsWith('https://qimo.invalid/attachments/')) visitLink(src)
      },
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

  const input = reading ? undefined : trackComposition(scroller)
  const imageObserver = reading
    ? instance.registry?.getCardClass('image')?.pluginInstance.intersectionObserver
    : undefined
  const readingImages = imageObserver && scheduleReadingImages(imageObserver)
  const unbind = reading ? undefined : bindLakeShortcuts(root, instance, virtual, report)
  const themeObserver = new MutationObserver(syncTheme)
  let click: MouseEvent | undefined
  function captureClick(event: MouseEvent) {
    const anchor = event.target instanceof Element && event.target.closest('a')
    if (anchor && anchor.hostname === 'qimo.invalid') event.preventDefault()
    click =
      root.isConnected && !root.closest('[inert]') && event.isTrusted && event.button === 0
        ? event
        : undefined
  }

  function visitLink(url: string) {
    // Only a Lake event emitted synchronously during a real user click may leave the WebView.
    if (!click || click.eventPhase === Event.NONE) return
    if (url.startsWith('https://qimo.invalid/') || /^mailto:/i.test(url)) click.preventDefault()
    const mode = modeFor(click)
    click = undefined
    if (!/^(https?:\/\/|mailto:)/i.test(url)) return
    if (onMarkdownLink && url.startsWith('https://qimo.invalid/markdown/')) return onMarkdownLink(url, mode)
    visitPage(url, true, mode).catch((error) => report(String(error)))
  }

  function destroy() {
    linkResolvers.delete(root)
    readingImages?.dispose()
    input?.dispose()
    unbind?.()
    themeObserver.disconnect()
    document.removeEventListener('click', captureClick, true)
    files.dispose()
    images.dispose()

    instance.destroy()
  }

  try {
    syncTheme()
    themeObserver.observe(document.documentElement, { attributeFilter: ['data-theme'] })
    document.addEventListener('click', captureClick, true)
    instance.on('visitLink', visitLink)
    linkResolvers.set(root, {
      href(id) {
        const attrs = instance.kernel.model.document.getNodeById(id)?.attrs
        const url = attrs?.src || attrs?.href
        return url && (markdownLinks?.[url] ?? url)
      },
      selectTrigger() {
        // Lake pastes at its model selection, which may lag DOM selectionchange.
        const { editing } = instance.kernel.model
        const job = editing.newJob()
        const { end } = job.getSelection().firstRange
        if (end.node.data?.slice(end.offset - 2, end.offset) !== '[[')
          throw new Error('光标位置已改变，请重新插入')
        job.setSelection([job.newRange(job.newPosition(end.node, end.offset - 2), end)])
        editing.commitJob(job)
      },
    })
    if (!reading) images.attach(instance)
    instance.setDocument('text/lake', content || '<p></p>')
  } catch (error) {
    destroy()
    throw error
  }

  function serialize() {
    try {
      const content = instance.getDocument('text/lake', folder ? undefined : { includeMeta: true })
      rememberMedia(content)
      const plainText = folder ? '' : instance.getDocument('text/plain').trim()
      return { content, plainText }
    } finally {
      // Replace Lake 1.71's empty silent serialization job with a user job.
      // requestFlush() would also repaint the old selection over live input.
      if (!reading) instance.kernel.model.editing.newJob()
    }
  }

  async function snapshot() {
    if (input) await images.waitForImages(input.pendingInput)
    return serialize()
  }

  // Only a plain, untouched document can be replaced in place. Cards may have
  // pending callbacks or third-party views, and require the full destroy path.
  const reusableText = !reading && simpleText(content)
  function acceptsText(next: string) {
    return reusableText && simpleText(next) && largeDocument(next) === virtual
  }

  return {
    instance,
    images,
    readingImages,
    undoMedia,
    pendingInput: input?.pendingInput,
    serialize,
    snapshot,
    destroy,
    virtual,
    tiled,
    acceptsText,
  }
}

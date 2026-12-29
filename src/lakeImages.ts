import { invoke } from '@tauri-apps/api/core'
import type { Lake } from './lake'

export interface ImageValue {
  src: string
  name?: string
  width?: number
  status: string
  errorMessage?: string
  original?: { width?: number; height?: number; ratio?: number; from?: string }
}

export interface ImageInfo {
  id: number
  width: number
  height: number
  tileHeight?: number | null
}

export interface ImageEvent {
  id: string
  file?: File
  content?: string
  url?: string
}

export interface FailedImage {
  id: string
  message: string
  canRetry: boolean
}

interface ClipboardPayload {
  types: string[]
  getData(type: 'text/html' | 'text/plain'): string | null
  clipboardData: DataTransfer
  setData(type: string, data: string): void
  setTypes(types: string[]): void
}

export const localImage = /^qimo:\/\/localhost\/images\/([1-9]\d*)$/
const externalMessage = '已略过外部图片。请复制图片本身、粘贴截图或选择本地文件。'
const uploadFailure = '图片写入失败，请重试或移除失败的图片'
const maxSourceBytes = 256 * 1024 * 1024

async function writeImage(data: File | string) {
  let buffer: ArrayBuffer
  if (typeof data === 'string') {
    if (!/^data:image\//i.test(data) && !data.startsWith('blob:')) throw new Error(externalMessage)
    buffer = await (await fetch(data)).arrayBuffer()
  } else {
    if (data.size > maxSourceBytes) throw new Error('单张原图不能超过 256 MiB')
    buffer = await data.arrayBuffer()
  }
  const info = await invoke<ImageInfo>('save_image_info', new Uint8Array(buffer))
  return {
    url: 'qimo://localhost/images/' + info.id,
    size: buffer.byteLength,
    filename: typeof data === 'string' ? '图片' : data.name,
    info,
  }
}

function dimensions(value: ImageValue, info: ImageInfo) {
  const { width, height } = info
  const { ratio = 1, from } = value.original ?? {}
  return {
    original: { type: 'binary', width, height, ratio, from },
    width:
      value.width ||
      Math.max(1, Math.round(width / (from === 'paste' ? window.devicePixelRatio : ratio))),
  }
}

export function createImageBridge(
  report: (message: string) => void,
  failed: (images: FailedImage[]) => void,
) {
  let editor: Lake
  let disposed = false
  let queue = Promise.resolve()
  const pending = new Map<string, File | string>()
  const sizes = new Map<string, ImageInfo>()
  const failures = new Map<string, FailedImage>()

  // Serialize binary IPC before reading a File. A multi-file drop must not allocate every buffer at once.
  function upload(data: File | string) {
    const result = queue.then(async () => {
      const image = await writeImage(data).catch((error) => {
        throw error instanceof Error ? error : new Error(String(error))
      })
      sizes.set(image.url, image.info)
      return image
    })
    queue = result.then(
      () => {},
      () => {},
    )
    return result
  }

  // Lake's default task renders the original blob immediately, even for a multi-file drop.
  // Keep the native placeholder until Rust supplies a bounded display image and original size.
  const { BaseTask } = window.Doc.FrameworkInfra
  class DatabaseImageTask extends BaseTask {
    readonly id = window.Doc.FrameworkUtils.uuid()
    private result?: Awaited<ReturnType<typeof writeImage>>

    constructor(private data: File | string | undefined) {
      super()
    }

    getResourceURL() {
      return null
    }

    async run() {
      this.emit(BaseTask.EVENT_START)
      try {
        this.result ??= await upload(this.data!)
        this.emit(BaseTask.EVENT_SUCCESS, this.result)
      } catch (error) {
        this.emit(BaseTask.EVENT_ERROR, error)
        return
      }

      // Lake keeps the task and its upload event alive with the card. Once
      // synchronous success listeners have run, only the local URL is needed.
      this.data = undefined
      if (!disposed) {
        const service = editor.getService(window.Doc.Plugins.Image.IImageEditorService.ID)
        const event = service?.getImageUploadData(this)
        if (event) {
          delete event.file
          delete event.content
          delete event.url
        }
      }
      return this.result
    }
  }

  function createUploadTask({ data }: { data: File | string }) {
    return new DatabaseImageTask(data)
  }

  // A native Lake copy carries the original dimensions. Plain HTML from another
  // application may only contain the URL. Restore these few records at paste time.
  function restoreDimensions(sources: Set<string>) {
    const model = editor.kernel.model.document
    const existing = new Set(model.getNodesByName('image').map((card) => card.id))
    queue = queue.then(async () => {
      if (disposed) return
      for (const card of model.getNodesByName('image')) {
        const { src } = card.attrs.value
        if (existing.has(card.id) || !card.isConnected || !sources.has(src)) continue
        const id = Number(localImage.exec(src)?.[1])
        try {
          const info = sizes.get(src) ?? (await invoke<ImageInfo>('get_image_info', { id }))
          if (disposed) return
          sizes.set(src, info)
          const value = node(card.id)
          if (value?.src === src) applyDimensions(card.id, value, info)
        } catch (error) {
          if (!disposed && card.isConnected) recordFailure(card.id, String(error))
        }
      }
    })
  }

  // Let Lake retain its native clipboard formats, selection and undo logic. Clean external HTML
  // in an inert template before its image nodes reach the browser's image loader.
  const clipboard = {
    match: (payload: ClipboardPayload) =>
      !payload.types.some((type) => type === 'text/lake' || type === 'text/ne-inode'),
    process(payload: ClipboardPayload) {
      const html = payload.getData('text/html') || ''
      const files = Array.from(payload.clipboardData.files).filter((file) =>
        file.type.startsWith('image/'),
      )
      if (!/<img\b/i.test(html)) {
        if (files.length && !html) payload.setTypes(['Files'])
        const text = payload.getData('text/plain')?.trim()
        if (
          !files.length &&
          text &&
          /^https?:\/\/\S+\.(?:png|jpe?g|gif|webp|svg|avif|heic)(?:[?#]\S*)?$/i.test(text)
        ) {
          report(externalMessage)
        }
        return
      }

      const fragment = document.createElement('template')
      fragment.innerHTML = html
      const sources = new Set<string>()
      const images = fragment.content.querySelectorAll('img')
      let skipped = 0
      let strippedSrcset = false
      for (const img of images) {
        if (img.hasAttribute('srcset')) {
          img.removeAttribute('srcset')
          strippedSrcset = true
        }
        const src = img.getAttribute('src') || ''
        if (localImage.test(src)) {
          sources.add(src)
        } else if (!/^data:image\//i.test(src)) {
          img.remove()
          skipped++
        }
      }
      if (sources.size) restoreDimensions(sources)
      if (skipped || strippedSrcset) payload.setData('text/html', fragment.innerHTML)
      if (!skipped) return
      if (skipped > files.length) report(externalMessage)
      if (skipped === images.length && !fragment.content.textContent?.trim()) {
        payload.setTypes(files.length ? ['Files'] : [])
        return
      }

      if (files.length) {
        // A browser copy may supply both an external URL and the image bytes.
        queueMicrotask(() => {
          if (!disposed)
            editor.kernel.execCommand('paste', {
              types: ['Files'],
              getData: (type: string) => (type === 'Files' ? files : null),
            })
        })
      }
    },
  }

  function node(id: string) {
    const card = editor.kernel.model.document.getNodeById(id)
    return card?.isConnected ? card.attrs.value : undefined
  }

  function applyDimensions(id: string, value: ImageValue, info: ImageInfo) {
    if (info.width === value.original?.width && info.height === value.original?.height) return
    // The true flag selects Lake's automatic update, keeping metadata out of the user's undo stack.
    editor.execCommand('setCardValue', true, id, { ...value, ...dimensions(value, info) })
  }

  function recordFailure(id: string, message: string) {
    failures.set(id, { id, message, canRetry: pending.has(id) })
    failed([...failures.values()])
  }

  function forget(id: string) {
    pending.delete(id)
    if (failures.delete(id)) failed([...failures.values()])
  }

  function reconcile() {
    if (disposed) return
    for (const id of pending.keys()) {
      const value = node(id)
      if (!value) {
        forget(id)
      } else if (value.status === 'error') {
        if (!failures.has(id)) recordFailure(id, value.errorMessage || '图片写入失败')
      } else if (value.status === 'done') {
        forget(id)
        // Lake can resolve the reduced display rendition before the original dimensions arrive.
        const info = sizes.get(value.src)
        if (info) applyDimensions(id, value, info)
      }
    }
    for (const id of failures.keys()) {
      if (!node(id)) forget(id)
    }
  }

  function attach(instance: Lake) {
    editor = instance
    editor.on('imageUpload', ({ id, file, content, url }) => {
      const data = file ?? content ?? url
      if (data) pending.set(id, data)
    })
    editor.on('contentchange', () => {
      if (pending.size || failures.size) queueMicrotask(reconcile)
    })
  }

  async function retry(id: string) {
    const data = pending.get(id)
    if (!data) return
    try {
      const image = await upload(data)
      if (disposed) return
      const value = node(id)
      if (!value) return
      editor.execCommand('setCardValue', true, id, {
        ...value,
        ...dimensions(value, image.info),
        src: image.url,
        name: image.filename,
        size: image.size,
        status: 'done',
        errorMessage: undefined,
      })
      reconcile()
    } catch (error) {
      if (!disposed && node(id)) recordFailure(id, String(error))
    }
  }

  function remove(id: string) {
    editor.execCommand('deleteCard', id)
    reconcile()
  }

  async function waitForImages() {
    // Lake considers a failed card complete and silently skips it during serialization.
    // Check the connected model nodes, including cards outside the virtual viewport.
    let previous: Promise<void> | undefined
    for (let idle = 0; idle < 100; idle++) {
      // Lake starts large batches in waves. Count only time without new work.
      if (queue !== previous) idle = 0
      previous = queue
      await previous
      if (disposed) throw new Error('编辑器已关闭')
      reconcile()
      if (failures.size) throw new Error(uploadFailure)
      let ready = true
      for (const card of editor.kernel.model.document.getNodesByName('image')) {
        if (!card.isConnected) continue
        const value = card.attrs.value
        if (value.status === 'error' || (value.status === 'done' && !localImage.test(value.src))) {
          recordFailure(card.id, value.errorMessage || '图片未写入本地数据库')
          throw new Error(uploadFailure)
        }
        if (value.status !== 'done') ready = false
      }
      if (ready && editor.canGetDocument?.() !== false) return
      await new Promise((resolve) => setTimeout(resolve, 50))
    }
    throw new Error('仍有内容正在处理，请稍后重试')
  }

  function dispose() {
    disposed = true
    pending.clear()
    sizes.clear()
    failures.clear()
  }

  return { attach, createUploadTask, clipboard, waitForImages, retry, remove, dispose }
}

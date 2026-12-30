import { invoke } from '@tauri-apps/api/core'
import type { ImageFolder } from './lakeImages'

const chunkSize = 1024 * 1024
let queue = Promise.resolve()

export function attachmentBridge(
  report: (message: string) => void,
  rememberMedia: (url: string) => void,
  folder?: ImageFolder,
) {
  let disposed = false
  let pending: Promise<void> | undefined

  async function write(file: File, progress: (ratio: number) => void) {
    const token = window.Doc.FrameworkUtils.uuid()
    const headers: Record<string, string> = {
      'x-qimo-upload': token,
      'x-qimo-size': String(file.size),
      'x-qimo-name': encodeURIComponent(file.name),
    }
    if (folder) {
      headers['x-qimo-folder'] = folder.id
      headers['x-qimo-note'] = encodeURIComponent(folder.path)
    }
    try {
      let offset = 0
      do {
        if (disposed) throw new Error('编辑器已关闭')
        const bytes = new Uint8Array(await file.slice(offset, offset + chunkSize).arrayBuffer())
        headers['x-qimo-offset'] = String(offset)
        const url = await invoke<string | null>('upload_attachment', bytes, { headers })
        offset += bytes.length
        progress(file.size ? offset / file.size : 1)
        if (url && offset === file.size) {
          rememberMedia(url)
          return { url, size: file.size, filename: file.name }
        }
        if (url || !bytes.length) break
      } while (offset < file.size)
      throw new Error('附件数据不完整')
    } catch (error) {
      await invoke('cancel_attachment_upload', { token }).catch(() => {})
      const message = error instanceof Error ? error.message : String(error)
      if (!disposed) report('附件保存失败，' + message)
      throw new Error(message)
    }
  }

  function createUploadPromise(file: File, progress: (ratio: number) => void) {
    const result = queue.then(() => write(file, progress))
    // The next file starts only after the previous upload has released its temporary file.
    const task = result.then(
      () => {},
      () => {},
    )
    queue = task
    pending = task
    task.then(() => {
      if (pending === task) pending = undefined
    })
    return result
  }

  return {
    createUploadPromise,
    pending: () => pending,
    dispose() {
      disposed = true
    },
  }
}

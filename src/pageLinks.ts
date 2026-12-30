import { invoke } from '@tauri-apps/api/core'
import { externalStore } from './externalStore'
import { currentNote, openNote, type OpenMode } from './note'
import { followReference, headingOf, localUrl } from './references'

export const pageUrl = externalStore('')
let opening: Promise<void> | undefined

export function headingSlug(value: string) {
  return value.trim().toLowerCase().replace(/\s+/g, '-')
}

export function isWebAddress(address: string) {
  if (!/^https?:\/\//i.test(address)) return false
  try {
    const url = new URL(address)
    return !url.username && !url.password && !!url.hostname
  } catch {
    return false
  }
}

// The editor stays mounted while a private macOS web view covers the workspace.
export async function visitPage(url: string, external = true, mode: OpenMode = 'current') {
  const source = currentNote.get()
  if (source && localUrl.test(url)) return followReference(source, url, mode)
  if (/^mailto:/i.test(url)) return invoke<void>('open_url', { url })
  if (!isWebAddress(url)) throw new Error('请输入有效的 http 或 https 网址')
  const local = new URL(url)
  if (local.hostname === 'qimo.invalid') {
    const [, type, id] = local.pathname.split('/')
    if (type === 'documents' && /^[1-9]\d*$/.test(id)) {
      openNote({ id: Number(id) }, mode, { heading: headingOf(url) })
      return
    }
    if (type === 'attachments' && /^[0-9a-f]{64}$/.test(id)) {
      await invoke('export_attachment', { id, name: local.searchParams.get('name') })
      return
    }
    throw new Error('本地引用无效')
  }
  if (external) return invoke<void>('open_url', { url })
  if (pageUrl.get()) return
  pageUrl.set(url)
  try {
    opening = invoke<void>('open_page', { url })
    await opening
  } catch (error) {
    pageUrl.set('')
    throw error
  } finally {
    opening = undefined
  }
}

export async function returnToNote() {
  if (opening) await opening
  if (!pageUrl.get()) return
  await invoke('close_page')
  pageUrl.set('')
}

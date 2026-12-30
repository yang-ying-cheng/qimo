import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ImagePlus } from 'lucide-react'
import type { Book } from '../types'
import './BookIcon.css'

interface IconProps {
  book: Book
  size?: number
}

interface DialogProps {
  book: Book
  onClose(): void
  onSave(png: string | null): Promise<void>
}

interface IconEntry {
  baseId: number
  png: string | null
  views: Set<(png: string | null) => void>
}

const glyphs = new Intl.Segmenter(undefined, { granularity: 'grapheme' })
const tones = ['jade', 'apricot', 'sky', 'lilac', 'rose', 'teal']
const icons = new Map<string, IconEntry>()
let generation = 0

function load(entry: IconEntry) {
  const started = generation
  invoke<string | null>('get_book_icon', { baseId: entry.baseId })
    .then((png) => {
      if (started !== generation || !entry.views.size) return
      entry.png = png
      entry.views.forEach((show) => show(png))
    })
    .catch(() => {
      // Keep the initial visible. A later mount will retry the read.
    })
}

export function clearBookIcons() {
  generation++
  for (const entry of icons.values()) {
    entry.png = null
    entry.views.forEach((show) => show(null))
    load(entry)
  }
}

// Share a read across the sidebar, book list and preview. Drop its PNG when
// the last visible view leaves, even if the list itself stays mounted.
function watchIcon(key: string, baseId: number, show: (png: string | null) => void) {
  let entry = icons.get(key)
  if (!entry) {
    entry = { baseId, png: null, views: new Set() }
    icons.set(key, entry)
    load(entry)
  }
  entry.views.add(show)
  show(entry.png)
  return () => {
    entry.views.delete(show)
    if (!entry.views.size) icons.delete(key)
  }
}

const visibility = new WeakMap<Element, (visible: boolean) => void>()
let observer: IntersectionObserver | undefined

function Icon({ book, size = 24, preview }: IconProps & { preview?: string | null }) {
  const node = useRef<HTMLSpanElement>(null)
  const [stored, setStored] = useState<string | null>(null)
  const { id, name, iconVersion, hasIcon } = book

  useEffect(() => {
    if (!hasIcon || preview !== undefined) return
    const element = node.current!
    observer ??= new IntersectionObserver((entries) => {
      for (const item of entries) visibility.get(item.target)?.(item.isIntersecting)
    })
    let release: (() => void) | undefined
    visibility.set(element, (visible) => {
      if (visible) {
        release ??= watchIcon(id + '/' + (iconVersion ?? 0), id, setStored)
      } else {
        release?.()
        release = undefined
        setStored(null)
      }
    })
    observer.observe(element)
    return () => {
      observer?.unobserve(element)
      visibility.delete(element)
      release?.()
    }
  }, [id, iconVersion, hasIcon, preview])

  const png = preview === undefined ? stored : preview
  const initial = glyphs.segment(name.trimStart()).containing(0)?.segment ?? '栖'
  return (
    <span
      ref={node}
      className="book-icon"
      aria-hidden="true"
      style={{ width: size, height: size, fontSize: size * 0.55 }}
      data-tone={tones[Math.max(0, id - 1) % tones.length]}
      data-initial={png ? undefined : initial}
    >
      {png && <img alt="" draggable={false} src={'data:image/png;base64,' + png} />}
    </span>
  )
}

export default function BookIcon({ book, size }: IconProps) {
  return <Icon key={[book.id, book.hasIcon, book.iconVersion].join('/')} book={book} size={size} />
}

const edge = 128

async function squarePng(file: File) {
  // Decode directly from the local file with its EXIF orientation. Only the
  // cropped thumbnail goes through a canvas and crosses the IPC boundary.
  const image = await createImageBitmap(file, { imageOrientation: 'from-image' })
  try {
    const canvas = document.createElement('canvas')
    canvas.width = canvas.height = edge
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new Error()
    ctx.imageSmoothingQuality = 'high'
    const side = Math.min(image.width, image.height)
    const x = (image.width - side) / 2
    const y = (image.height - side) / 2
    ctx.drawImage(image, x, y, side, side, 0, 0, edge, edge)
    const png = canvas.toDataURL('image/png').split(',')[1]
    if (!png) throw new Error()
    return png
  } finally {
    image.close()
  }
}

export function BookIconDialog({ book, onClose, onSave }: DialogProps) {
  const dialog = useRef<HTMLDialogElement>(null)
  const input = useRef<HTMLInputElement>(null)
  const submit = useRef<HTMLButtonElement>(null)
  const [draft, setDraft] = useState<string | null>()
  const [loading, setLoading] = useState(false)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')
  const hasImage = draft === undefined ? book.hasIcon : !!draft
  const busy = loading || saving

  useLayoutEffect(() => {
    const modal = dialog.current!
    modal.showModal()
    return () => modal.close()
  }, [])

  useEffect(() => {
    if (!busy && draft !== undefined) submit.current?.focus()
  }, [draft, busy])

  async function choose(file: File) {
    setLoading(true)
    setError('')
    try {
      setDraft(await squarePng(file))
    } catch {
      setError('无法读取这张图片，请换一张图片重试。')
    } finally {
      setLoading(false)
    }
  }

  async function save(event: React.FormEvent) {
    event.preventDefault()
    if (busy || draft === undefined) return
    setSaving(true)
    setError('')
    try {
      await onSave(draft)
    } catch (error) {
      setError('保存失败，请重试。' + (error instanceof Error ? error.message : String(error)))
      setSaving(false)
    }
  }

  return (
    <dialog
      ref={dialog}
      className="book-icon-dialog"
      aria-labelledby="book-icon-title"
      onCancel={(event) => {
        event.preventDefault()
        if (!saving) onClose()
      }}
      onClick={(event) => {
        if (!saving && event.target === event.currentTarget) onClose()
      }}
    >
      <form className="confirm" onSubmit={save}>
        <h3 id="book-icon-title">知识库图标</h3>
        <div className="book-icon-preview">
          <Icon book={book} size={72} preview={draft} />
          <div className="book-icon-options">
            <strong title={book.name}>{book.name}</strong>
            <div>
              <input
                hidden
                ref={input}
                type="file"
                accept="image/*"
                disabled={busy}
                onChange={(event) => {
                  const file = event.currentTarget.files?.[0]
                  event.currentTarget.value = ''
                  if (file) void choose(file)
                }}
              />
              <button
                className="small-button"
                type="button"
                disabled={busy}
                onClick={() => input.current?.click()}
              >
                <ImagePlus />
                {hasImage ? '更换图片' : '上传图片'}
              </button>
              {hasImage && (
                <button
                  type="button"
                  className="small-button"
                  disabled={busy}
                  title="移除图片，使用知识库名称首字符"
                  onClick={() => {
                    setError('')
                    setDraft(book.hasIcon ? null : undefined)
                  }}
                >
                  恢复默认
                </button>
              )}
            </div>
          </div>
        </div>
        <div className="book-icon-hint" role="status">
          {loading
            ? '正在处理图片…'
            : draft && !book.hasIcon
              ? '首次使用自定义图标会升级资料库，旧版栖墨将无法打开升级后的资料库。'
              : '图片会居中裁剪为正方形，仅保存缩略图。'}
        </div>
        {error && <div role="alert">{error}</div>}
        <footer>
          <button className="small-button" type="button" disabled={saving} onClick={onClose}>
            取消
          </button>
          <button ref={submit} className="primary" disabled={busy || draft === undefined}>
            {saving ? '正在保存…' : '保存'}
          </button>
        </footer>
      </form>
    </dialog>
  )
}

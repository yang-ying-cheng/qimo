import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { CheckCircle2, ChevronRight, FileArchive, FileOutput, FileText, Folder } from 'lucide-react'
import type { Book, ExportFormat, ExportResult, ResourceLayout } from '../types'
import './TransferDialog.css'
import './BookExport.css'

const formats = {
  folder: { label: '导出为文件夹', icon: Folder },
  zip: { label: '导出为压缩包', icon: FileArchive },
  pdf: { label: '导出为 PDF', icon: FileText },
}
const layouts = [
  ['shared', '集中存储', '整库共用根目录下的 images 和 attachments 文件夹'],
  ['directory', '按目录存储', '每层目录分别存放该层文档引用的图片和附件'],
  ['document', '按文档存储', '每篇文档的资源放进同级的「文档名.assets」文件夹'],
] as const

export function ExportMenu({ onChoose }: { onChoose: (format: ExportFormat) => void }) {
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const submenu = useRef<HTMLDivElement>(null)
  const timer = useRef(0)
  useEffect(() => () => window.clearTimeout(timer.current), [])

  function enter(focus = true) {
    window.clearTimeout(timer.current)
    window.ReactDOM.flushSync(() => setOpen(true))
    if (focus) submenu.current?.querySelector('button')?.focus()
  }

  function keydown(event: React.KeyboardEvent) {
    if (event.key === 'ArrowRight') enter()
    else if (open && (event.key === 'ArrowLeft' || event.key === 'Escape')) {
      setOpen(false)
      trigger.current?.focus()
    } else return
    event.preventDefault()
    event.stopPropagation()
  }

  return (
    <div
      className="shelf-export"
      onKeyDown={keydown}
      onPointerEnter={() => {
        window.clearTimeout(timer.current)
        setOpen(true)
      }}
      onPointerLeave={() => {
        // Allow diagonal travel from the trigger to either end of the submenu.
        timer.current = window.setTimeout(() => {
          if (!submenu.current?.contains(document.activeElement)) setOpen(false)
        }, 200)
      }}
      onBlur={(event) => {
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setOpen(false)
      }}
    >
      <button
        ref={trigger}
        aria-expanded={open}
        onClick={(event) => {
          event.stopPropagation()
          enter(event.detail === 0)
        }}
      >
        <FileOutput />
        导出
        <ChevronRight />
      </button>
      {open && (
        <div className="popup export-options" role="group" aria-label="导出格式" ref={submenu}>
          {(Object.keys(formats) as ExportFormat[]).map((id) => {
            const { label, icon: Icon } = formats[id]
            return (
              <button key={id} onClick={() => onChoose(id)}>
                <Icon />
                {label}
              </button>
            )
          })}
        </div>
      )}
    </div>
  )
}

interface Props {
  book: Book
  format: ExportFormat
  layout: ResourceLayout
  result?: ExportResult
  error?: string
  busy: boolean
  onStart: (layout: ResourceLayout) => void
  onClose: () => void
}

export function ExportDialog({
  book, format, layout: initialLayout, result, error, busy, onStart, onClose,
}: Props) {
  const [layout, setLayout] = useState(initialLayout)
  const [revealError, setRevealError] = useState('')
  const action = useRef<HTMLButtonElement>(null)
  const { label, icon: Icon } = formats[format]
  const message = revealError || error

  useLayoutEffect(() => {
    if (!busy) action.current?.focus({ preventScroll: true })
  }, [busy])

  return (
    <div className="scrim">
      <section
        className="confirm transfer-dialog export-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="export-title"
      >
        <h3 id="export-title" aria-live="polite">
          {result ? <CheckCircle2 /> : <Icon />}
          {result ? '导出完成' : label}
        </h3>
        <div className="name" title={book.name}>{book.name}</div>
        {result ? (
          <>
            <div className="source">{result.path}</div>
            <div className="counts">
              <span>{result.done} 篇文档</span>
              <span>{result.images} 张图片</span>
              <span>{result.attachments} 个附件</span>
            </div>
          </>
        ) : format === 'pdf' ? (
          <div className="source">
            按原目录层级逐篇生成 PDF，图片嵌在正文中，附件另存到根目录的 attachments 文件夹。
          </div>
        ) : (
          <>
            <div className="source">
              {format === 'zip'
                ? '按原目录层级打包为 ZIP，包含 Markdown 文档和原图。'
                : '按原目录层级保存 Markdown 文档，图片保留原始文件。'}
            </div>
            <fieldset disabled={busy}>
              <legend>图片和附件的存放方式</legend>
              {layouts.map(([id, title, detail]) => (
                <label key={id}>
                  <input
                    type="radio"
                    name="layout"
                    value={id}
                    checked={layout === id}
                    onChange={() => setLayout(id)}
                  />
                  <span>
                    {title}
                    <small>{detail}</small>
                  </span>
                </label>
              ))}
            </fieldset>
          </>
        )}
        {message && <div role="alert">{message}</div>}
        <footer>
          {result ? (
            <>
              <button
                className="small-button"
                onClick={() => invoke('reveal_export').catch((reason) => setRevealError(String(reason)))}
              >
                在访达中显示
              </button>
              <button ref={action} className="primary" disabled={busy} onClick={onClose}>
                完成
              </button>
            </>
          ) : (
            <>
              <button className="small-button" disabled={busy} onClick={onClose}>取消</button>
              <button
                ref={action}
                className="primary"
                disabled={busy}
                onClick={() => onStart(layout)}
              >
                选择位置并导出
              </button>
            </>
          )}
        </footer>
      </section>
    </div>
  )
}

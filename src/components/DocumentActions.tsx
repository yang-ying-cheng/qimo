import React, { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  ChevronDown,
  Copy,
  Ellipsis,
  FileCode2,
  FileOutput,
  FileText,
  FolderInput,
  Info,
  Printer,
  Trash2,
  X,
} from 'lucide-react'
import { formatSize } from '../formatSize'
import type { DocumentOutput } from '../types'
import './DocumentActions.css'

export type DocumentPanel = 'info' | 'more'

interface Props {
  id: number
  panel: DocumentPanel
  onClose: () => void
  hasDraft: boolean
  onExport: (id: number, format: DocumentOutput) => void
  onCopy: (id: number) => void
  onMove: () => void
  onDelete: () => void
}

interface InfoResult {
  title: string
  book: string
  path: string
  createdAt: number | null
  updatedAt: number
  characters: number
  images: number
  attachments: number
  bytes: number
}

const tabs = [
  { name: 'info', label: '文档信息', Icon: Info },
  { name: 'more', label: '更多', Icon: Ellipsis },
] as const

export function DocumentActionButtons({ panel, onToggle }: {
  panel?: DocumentPanel
  onToggle: (panel: DocumentPanel) => void
}) {
  return (
    <div className="document-actions">
      {tabs.map(({ name, label, Icon }) => (
        <button
          key={name}
          className={'small-button' + (panel === name ? ' selected' : '')}
          aria-label={label}
          title={label}
          aria-expanded={panel === name}
          aria-controls={panel === name ? 'document-side' : undefined}
          onClick={() => onToggle(name)}
        >
          <Icon />
        </button>
      ))}
    </div>
  )
}

function DocumentInfo({ id, hasDraft }: Pick<Props, 'id' | 'hasDraft'>) {
  const [info, setInfo] = useState<InfoResult>()
  const [error, setError] = useState('')
  useEffect(() => {
    let active = true
    invoke<InfoResult>('document_info', { id }).then(
      (result) => active && setInfo(result),
      (reason) => active && setError(String(reason)),
    )
    return () => {
      active = false
    }
  }, [id])
  if (!info) return <div role="status">{error || '正在读取…'}</div>

  const date = (time: number | null) =>
    time ? new Date(time).toLocaleString('zh-CN', { hour12: false }) : '无记录'
  return (
    <>
      <h4>{info.title}</h4>
      {hasDraft && <p>有未发布的草稿，当前显示已发布内容</p>}
      <dl className="doc-details">
        <dt>知识库</dt>
        <dd>{info.book}</dd>
        <dt>所在目录</dt>
        <dd>{info.path || '根目录'}</dd>
        <dt>创建时间</dt>
        <dd>{date(info.createdAt)}</dd>
        <dt>更新时间</dt>
        <dd>{date(info.updatedAt)}</dd>
      </dl>
      <dl className="doc-counts">
        <dt>字符数</dt>
        <dd>{info.characters.toLocaleString()}</dd>
        <dt>图片</dt>
        <dd>{info.images.toLocaleString()} 张</dd>
        <dt>附件</dt>
        <dd>{info.attachments.toLocaleString()} 个</dd>
        <dt>文档大小</dt>
        <dd title="正文及去重后的本地资源">{formatSize(info.bytes)}</dd>
      </dl>
    </>
  )
}

function MoreActions({ id, onExport, onCopy, onMove, onDelete, onClose }: Props) {
  const [expanded, setExpanded] = useState(false)
  const exportButton = React.useRef<HTMLButtonElement>(null)
  function choose(action: () => void) {
    onClose()
    action()
  }
  function navigate(event: React.KeyboardEvent<HTMLDivElement>) {
    const { key, currentTarget, target } = event
    if (key === 'ArrowRight' && target === exportButton.current) {
      setExpanded(true)
    } else if (key === 'ArrowLeft' && expanded) {
      setExpanded(false)
      exportButton.current?.focus()
    } else if (key === 'ArrowUp' || key === 'ArrowDown') {
      const items = Array.from(currentTarget.querySelectorAll('button'))
      const index = items.indexOf(target as HTMLButtonElement)
      const step = key === 'ArrowUp' ? -1 : 1
      items[(index + step + items.length) % items.length]?.focus()
    } else return
    event.preventDefault()
  }
  return (
    <div className="doc-commands" onKeyDown={navigate}>
      <button autoFocus onClick={() => choose(() => onExport(id, 'print'))}>
        <Printer />打印
      </button>
      <button ref={exportButton} aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
        <FileOutput />导出<ChevronDown className="disclosure" />
      </button>
      {expanded && (
        <div className="doc-formats" role="group" aria-label="导出格式">
          <button onClick={() => choose(() => onExport(id, 'md'))}>
            <FileCode2 />MD 格式
          </button>
          <button onClick={() => choose(() => onExport(id, 'pdf'))}>
            <FileText />PDF 格式
          </button>
        </div>
      )}
      <hr />
      <button onClick={() => choose(() => onCopy(id))}>
        <Copy />复制
      </button>
      <button onClick={() => choose(onMove)}>
        <FolderInput />移动
      </button>
      <hr />
      <button className="remove" onClick={() => choose(onDelete)}>
        <Trash2 />删除
      </button>
    </div>
  )
}

export default function DocumentActions(props: Props) {
  const info = props.panel === 'info'
  const label = info ? '文档信息' : '更多'
  return (
    <aside
      id="document-side"
      className={info ? 'doc-side doc-info' : 'doc-side doc-more'}
      aria-label={info ? label : '文档操作'}
    >
      <header>
        <h3>{label}</h3>
        <button
          className="small-button"
          title="返回大纲"
          aria-label={'关闭' + label}
          onClick={props.onClose}
        >
          <X />
        </button>
      </header>
      {info ? <DocumentInfo id={props.id} hasDraft={props.hasDraft} /> : <MoreActions {...props} />}
    </aside>
  )
}

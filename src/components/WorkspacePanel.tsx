import React, { lazy, Suspense, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  ArrowLeft,
  ChevronRight,
  Keyboard,
  Download,
  FileText,
  History,
  Monitor,
  Moon,
  Search,
  Sun,
  X,
} from 'lucide-react'
import { hint } from '../shortcuts'
import { UpdateSettings } from './UpdateSettings'
import type { Updates } from '../updates'
import type { ResultDoc, Panel, Theme } from '../types'
import './WorkspacePanel.css'

const ShortcutSettings = lazy(() => import('./ShortcutSettings'))

interface Props {
  updates: Updates
  panel: Panel
  theme: Theme
  inert: boolean
  onClose: () => void
  onSwitchSettings: (name: 'settings' | 'shortcuts') => void
  onFail: (error: unknown) => void
  onOpen: (doc: ResultDoc) => void
  onRestore: (doc: ResultDoc) => void
  onPurge: (doc: ResultDoc) => void
  onSetTheme: (theme: Theme) => void
  onBackup: () => void
  onRecover: () => void
}

const titles = {
  search: '搜索',
  recent: '最近访问',
  trash: '回收站',
  settings: '设置',
  shortcuts: '快捷键',
}
const themes = [
  { value: 'system', title: '跟随系统', icon: Monitor },
  { value: 'light', title: '浅色', icon: Sun },
  { value: 'dark', title: '深色', icon: Moon },
] as const

export default function WorkspacePanel(props: Props) {
  const { panel, inert, onClose, onSwitchSettings } = props
  const closeButton = useRef<HTMLButtonElement>(null)
  useLayoutEffect(() => {
    if (panel !== 'search') closeButton.current?.focus()
  }, [panel])

  return (
    <div
      className="overlay"
      inert={inert ? '' : undefined}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
    >
      <section
        className={panel === 'shortcuts' ? 'modal wide' : 'modal'}
        role="dialog"
        aria-modal="true"
        aria-label={titles[panel]}
      >
        <header>
          <h2>
            {panel === 'shortcuts' && (
              <button aria-label="返回设置" onClick={() => onSwitchSettings('settings')}>
                <ArrowLeft size={18} />
              </button>
            )}
            {titles[panel]}
          </h2>
          <button ref={closeButton} aria-label="关闭" onClick={() => onClose()}>
            <X size={18} />
          </button>
        </header>

        {panel === 'settings' ? (
          <div className="settings">
            <h3>外观</h3>
            <div className="themes">
              {themes.map(({ value, icon: Icon, title }) => (
                <button
                  key={value}
                  aria-pressed={props.theme === value}
                  onClick={() => props.onSetTheme(value)}
                >
                  <Icon size={16} />
                  {title}
                </button>
              ))}
            </div>
            <div className="keyboard-entry">
              <button aria-label="快捷键" onClick={() => onSwitchSettings('shortcuts')}>
                <Keyboard size={17} /> 快捷键
                <small>{hint('shortcuts')}</small>
                <ChevronRight size={16} />
              </button>
            </div>
            <h3>本地数据</h3>
            <p>一份备份包含全部知识库、文档、图片和回收站内容。恢复时会替换当前数据。</p>
            <div className="actions">
              <button onClick={() => props.onBackup()}>
                <Download size={15} />
                备份数据
              </button>
              <button onClick={() => props.onRecover()}>
                <History size={15} />
                从备份恢复
              </button>
            </div>
            <UpdateSettings updates={props.updates} />
          </div>
        ) : panel === 'shortcuts' ? (
          <Suspense fallback={null}>
            <ShortcutSettings onFail={props.onFail} />
          </Suspense>
        ) : (
          <Documents
            panel={panel}
            onOpen={props.onOpen}
            onRestore={props.onRestore}
            onPurge={props.onPurge}
          />
        )}
      </section>
    </div>
  )
}

type DocumentProps = Pick<Props, 'onOpen' | 'onRestore' | 'onPurge'> & {
  panel: 'search' | 'trash' | 'recent'
}

interface Request {
  term: string
  page: number
  composing: boolean
}
interface Result {
  request: Request
  docs: ResultDoc[]
  error?: string
}

const pageSize = 30
const fileIcon = <FileText size={17} />
let time: Intl.DateTimeFormat | undefined

function recentTime(timestamp: number) {
  time ??= new Intl.DateTimeFormat('zh-CN', {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
  return time.format(timestamp)
}

// Each panel is keyed by the workspace. Keep only its latest request while an IPC read is running.
function Documents({ panel, onOpen, onRestore, onPurge }: DocumentProps) {
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const inFlight = useRef<Promise<void>>()
  const [request, setRequest] = useState<Request>({ term: '', page: 0, composing: false })
  const { term, page, composing } = request
  const [result, setResult] = useState<Result>()
  const [selected, setSelected] = useState(-1)
  const response = result?.request === request ? result : undefined
  const docs = response?.docs ?? []

  function commitInput() {
    if (!input.current) return
    const term = input.current.value.trim()
    setRequest((prev) =>
      !prev.composing && prev.term === term ? prev : { term, page: 0, composing: false },
    )
  }

  useLayoutEffect(() => {
    const field = input.current
    if (!field) return
    field.focus()
    // WebKit can commit composition on blur without a final input event.
    field.addEventListener('change', commitInput)
    return () => field.removeEventListener('change', commitInput)
  }, [])

  useLayoutEffect(() => {
    setSelected(-1)
    if (panel === 'search' && (!term || composing)) return

    let active = true
    function load() {
      if (!active) return
      const args = { offset: page * pageSize, ...(panel === 'search' ? { query: term } : {}) }
      inFlight.current = invoke<ResultDoc[]>(panel + '_documents', args)
        .then((docs) => {
          if (!active) return
          setResult({ request, docs })
          if (list.current) list.current.scrollTop = 0
        })
        .catch((error) => {
          if (active) setResult({ request, docs: [], error: String(error) })
        })
        .finally(() => {
          inFlight.current = undefined
        })
    }
    if (inFlight.current) void inFlight.current.then(load)
    else load()
    return () => {
      active = false
    }
  }, [panel, request])

  function placeholder() {
    if (composing) return '输入中…'
    if (panel === 'search' && !term) return '输入关键词，搜索全部知识库'
    if (!response) return panel === 'search' ? '正在搜索…' : '加载中…'
    if (response.error) return response.error
    if (page) return '已到最后一页'
    if (panel === 'search') return '未找到相关文档'
    return panel === 'recent' ? '暂无最近访问的文档' : '回收站为空'
  }

  function navigate(event: React.KeyboardEvent<HTMLInputElement>) {
    if (composing || event.nativeEvent.isComposing || event.keyCode === 229 || !docs.length) return
    if (event.key === 'Enter') onOpen(docs[Math.max(0, selected)])
    else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      const next = selected + (event.key === 'ArrowDown' ? 1 : -1)
      const index = Math.max(0, Math.min(docs.length - 1, next))
      setSelected(index)
      list.current?.children[index]?.scrollIntoView({ block: 'nearest' })
    } else return
    event.preventDefault()
  }

  // Render pasted text literally, including markup and regular expression characters.
  const lowerTerm = term.toLowerCase()
  function highlight(value: string) {
    const start = lowerTerm ? value.toLowerCase().indexOf(lowerTerm) : -1
    if (start < 0) return value
    const end = start + term.length
    return (
      <>
        {value.slice(0, start)}
        <mark>{value.slice(start, end)}</mark>
        {value.slice(end)}
      </>
    )
  }

  const Entry = panel === 'trash' ? 'div' : 'button'
  return (
    <>
      {panel === 'search' && (
        <label className="search">
          <Search size={17} />
          <input
            ref={input}
            aria-label="搜索全部知识库"
            placeholder="搜索文档标题和正文"
            onCompositionStart={() => setRequest((prev) => ({ ...prev, composing: true }))}
            onCompositionEnd={commitInput}
            onInput={(event) => {
              if (!composing && !(event.nativeEvent as InputEvent).isComposing) commitInput()
            }}
            onKeyDown={navigate}
          />
        </label>
      )}
      <div className="list" ref={list}>
        {!docs.length && (
          <p className="placeholder" role="status">
            {placeholder()}
          </p>
        )}
        {docs.map((doc, index) => (
          <div key={doc.id} className={index === selected ? 'row highlighted' : 'row'}>
            <Entry className="entry" onClick={panel === 'trash' ? undefined : () => onOpen(doc)}>
              {fileIcon}
              <span className="details">
                <span>{highlight(doc.title || '未命名文档')}</span>
                <small>{doc.path}</small>
                {panel === 'search' && doc.snippet && (
                  <small className="snippet">{highlight(doc.snippet)}</small>
                )}
              </span>
              {panel === 'recent' && doc.lastOpenedAt !== null && (
                <small>{recentTime(doc.lastOpenedAt)}</small>
              )}
            </Entry>
            {panel === 'trash' && (
              <>
                <button onClick={() => onRestore(doc)}>恢复</button>
                <button className="danger" onClick={() => onPurge(doc)}>
                  彻底删除
                </button>
              </>
            )}
          </div>
        ))}
      </div>
      {(page > 0 || docs.length === pageSize) && (
        <footer>
          <button disabled={!page} onClick={() => setRequest({ ...request, page: page - 1 })}>
            上一页
          </button>
          第 {page + 1} 页
          <button
            disabled={docs.length < pageSize}
            onClick={() => setRequest({ ...request, page: page + 1 })}
          >
            下一页
          </button>
        </footer>
      )}
    </>
  )
}

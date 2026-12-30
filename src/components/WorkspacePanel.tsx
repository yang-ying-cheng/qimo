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
  Sun,
  X,
} from 'lucide-react'
import { noteKey, recentFiles, type Note, type RecentFile } from '../note'
import type { LocalFolder } from '../folderTypes'
import type { SearchMatch } from '../search'
import SearchCenter, { SearchSettings } from './SearchCenter'
import { ReferenceSettings } from './References'
import ReadingSettings, { WindowSettings } from './ReadingSettings'
import { hint } from '../shortcuts'
import { UpdateSettings } from './UpdateSettings'
import type { Updates } from '../updates'
import type { Book, ResultDoc, Panel, Theme } from '../types'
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
  books: Book[]
  folders: LocalFolder[]
  baseId: number | null
  folderId?: string
  current?: Note
  onOpen: (note: Note, newTab: boolean, match?: SearchMatch) => void
  onRestore: (doc: ResultDoc) => void
  onPurge: (doc: ResultDoc) => void
  onSetTheme: (theme: Theme) => void
  onBackup: () => void
  onCleanup: () => void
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
  const [section, setSection] = useState('通用')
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
        className={panel === 'shortcuts' ? 'modal wide' : panel === 'search' ? 'modal search-modal' : 'modal'}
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
            <nav className="setting-sections" aria-label="设置分类">
              {['通用', '正文与排版', '标签与专注', '搜索', '知识网络'].map((label) =>
                <button key={label} aria-pressed={section === label} onClick={() => setSection(label)}>{label}</button>)}
            </nav>
            {section === '正文与排版' ? <ReadingSettings /> :
              section === '标签与专注' ? <WindowSettings /> :
              section === '搜索' ? <SearchSettings /> :
              section === '知识网络' ? <ReferenceSettings /> : <>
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
            <p>一份备份包含全部知识库、文档、图片、附件和回收站内容。恢复时会替换当前数据。</p>
            <div className="actions">
              <button onClick={() => props.onBackup()}>
                <Download size={15} />
                备份数据
              </button>
              <button onClick={props.onCleanup}>清理未引用资源</button>
              <button onClick={() => props.onRecover()}>
                <History size={15} />
                从备份恢复
              </button>
            </div>
            <UpdateSettings updates={props.updates} />
            </> }
          </div>
        ) : panel === 'search' ? (
          <SearchCenter {...props} />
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
  panel: 'trash' | 'recent'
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

type Row = ResultDoc | RecentFile

// Remember only the two offsets for each visited page. Local recents never
// enter the library, and paging back does not require rereading the full history.
function Documents({ panel, onOpen, onRestore, onPurge }: DocumentProps) {
  const files = recentFiles.useValue()
  const [pages, setPages] = useState([{ offset: 0, file: 0 }])
  const cursor = pages[pages.length - 1]
  const [result, setResult] = useState<{ rows: Row[]; error?: string }>()
  const list = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    let active = true
    setResult(undefined)
    void invoke<ResultDoc[]>(panel + '_documents', { offset: cursor.offset })
      .then((docs) => {
        if (!active) return
        const local = panel === 'recent' ? files.slice(cursor.file, cursor.file + pageSize) : []
        const rows = local.length ? [...docs, ...local]
          .sort((a, b) => (b.lastOpenedAt ?? 0) - (a.lastOpenedAt ?? 0))
          .slice(0, pageSize) : docs
        setResult({ rows })
        if (list.current) list.current.scrollTop = 0
      })
      .catch((error) => {
        if (active) setResult({ rows: [], error: String(error) })
      })
    return () => { active = false }
  }, [panel, cursor, files])
  const rows = result?.rows ?? []
  const Entry = panel === 'trash' ? 'div' : 'button'
  return (
    <>
      <div className="list" ref={list}>
        {!rows.length && <p className="placeholder" role="status">
          {!result ? '加载中…' : result.error || (pages.length > 1 ? '已到最后一页' :
            panel === 'recent' ? '暂无最近访问的文档' : '回收站为空')}
        </p>}
        {rows.map((row) => {
          const local = 'folderId' in row
          const target: Note = local ? row : { id: row.id, title: row.title, baseId: row.baseId, subtitle: row.path }
          return (
            <div key={noteKey(target)} className="row">
              <Entry className="entry" onClick={panel === 'trash' ? undefined : (event) => onOpen(target, event.metaKey)}>
                {fileIcon}
                <span className="details">
                  <span>{row.title || '未命名文档'}</span>
                  <small>{local ? row.subtitle : row.path}</small>
                </span>
                {panel === 'recent' && row.lastOpenedAt != null && <small>{recentTime(row.lastOpenedAt)}</small>}
              </Entry>
              {panel === 'trash' && !local && <>
                <button onClick={() => onRestore(row)}>恢复</button>
                <button className="danger" onClick={() => onPurge(row)}>彻底删除</button>
              </>}
            </div>
          )
        })}
      </div>
      {(pages.length > 1 || rows.length === pageSize) && (
        <footer>
          <button disabled={pages.length === 1} onClick={() => setPages(pages.slice(0, -1))}>上一页</button>
          第 {pages.length} 页
          <button disabled={rows.length < pageSize} onClick={() => {
            const local = rows.filter((row) => 'folderId' in row).length
            setPages([...pages, { file: cursor.file + local, offset: cursor.offset + rows.length - local }])
          }}>下一页</button>
        </footer>
      )}
    </>
  )
}

import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { BookOpen, CircleHelp, Folder, History, Search, X } from 'lucide-react'
import { noteKey, type Note } from '../note'
import { openBatch } from '../batch'
import type { Book } from '../types'
import type { LocalFolder } from '../folderTypes'
import {
  enhancedSearch, history, preferences, remember, saveSearchSettings, searchNotes,
  type SearchFilter, type SearchHit, type SearchMatch, type SearchPreferences, type SearchStatus,
} from '../search'
import './SearchCenter.css'

interface Props {
  books: Book[]
  folders: LocalFolder[]
  current?: Note
  baseId: number | null
  folderId?: string
  onOpen: (note: Note, newTab: boolean, match: SearchMatch) => void
  onClose?: () => void
  onFail: (error: unknown) => void
}

const pageSize = 30
const fields = { all: '全部内容', title: '标题', content: '正文', path: '路径', file: '附件名', ocr: '图片文字' }
const scopes = { all: '全部来源', books: '所有知识库', folders: '所有文件夹', current: '当前来源' }
const sort = { relevance: '相关度', updated: '最近修改', recent: '最近打开' }
const times = { '0': '不限时间', '1': '今天', '7': '近 7 天', '30': '近 30 天', '365': '近一年' }

function options(values: Record<string, string>) {
  return Object.entries(values).map(([key, label]) => <option key={key} value={key}>{label}</option>)
}

function useStatus(enabled: boolean) {
  const [status, setStatus] = useState<SearchStatus>()
  useEffect(() => {
    if (!enabled) return
    let active = true
    let timer = 0
    function read() {
      void invoke<SearchStatus>('search_status').then((next) => {
        if (!active || !next) return
        setStatus(next)
        timer = window.setTimeout(read, next.running ? 850 : 3500)
      }).catch(() => {})
    }
    read()
    return () => { active = false; clearTimeout(timer) }
  }, [enabled])
  return status
}

export function SearchSettings() {
  const enabled = enhancedSearch.useValue()
  const settings = preferences.useValue()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const status = useStatus(enabled)
  async function update(patch: Partial<SearchPreferences>, action = '') {
    setBusy(true)
    setError('')
    try {
      await saveSearchSettings({ ...settings, ...patch }, action)
    } catch (error) {
      setError(String(error))
    } finally {
      setBusy(false)
    }
  }
  if (!enabled) return null
  return (
    <section className="search-settings">
      <h3>搜索</h3>
      <label>默认搜索范围
        <select value={settings.scope} onChange={(e) => update({ scope: e.target.value })}>{options(scopes)}</select>
      </label>
      <label>保留搜索历史
        <input type="checkbox" checked={settings.history} onChange={(e) => update({ history: e.target.checked })} />
      </label>
      <label>为 Markdown 文件夹建立本地索引
        <input type="checkbox" checked={settings.folders} onChange={(e) => update({ folders: e.target.checked })} />
      </label>
      <p>关闭后清除文件夹索引，搜索时直接读取源文件。Markdown 正文和图片始终保留在原处。</p>
      <label>离线识别图片文字
        <input type="checkbox" checked={settings.ocr} onChange={(e) => update({ ocr: e.target.checked, paused: false })} />
      </label>
      <p>使用 macOS 在本机逐张识别知识库和已索引文件夹中的图片。关闭后清除识别结果。</p>
      {status && <p role="status">
        {status.running && <>正在处理 · 已检查 {status.done} 篇 · </>}
        已索引 {status.indexed} 个文件 · {(status.bytes / 1048576).toFixed(1)} MB
        {settings.ocr && <> · 已识别 {status.recognized} 张 · 待识别 {status.pending} 张</>}
        {!!status.failed && <> · 已跳过 {status.failed} 项</>}
      </p>}
      {(error || status?.error) && <p role="alert">{error || status?.error}</p>}
      <div className="actions">
        {settings.ocr && <button disabled={busy} onClick={() => update({ paused: !settings.paused })}>
          {settings.paused ? '继续识别' : '暂停识别'}
        </button>}
        <button disabled={busy} onClick={() => update({}, 'rebuild')}>重建索引</button>
        <button disabled={busy} onClick={() => update({ folders: false, ocr: false }, 'clear')}>关闭并清除索引</button>
        <button onClick={() => remember([])}>清空历史</button>
      </div>
    </section>
  )
}

interface Request {
  query: string
  page: number
  composing: boolean
  source: string
  field: string
  sort: string
  days: string
}

function resolve(request: Request, props: Props): SearchFilter {
  const { source, sort, field, days } = request
  const filter: SearchFilter = { scope: source, sort, field }
  const folder = props.folderId || props.current?.folderId
  if (source === 'current' || source === 'directory') {
    if (folder) filter.folderId = folder
    else if (props.baseId != null) filter.baseId = props.baseId
    if (source === 'directory' && props.current?.path) filter.directory = props.current.path.split('/').slice(0, -1).join('/')
  }
  if (source.startsWith('book:')) filter.baseId = Number(source.slice(5))
  if (source.startsWith('folder:')) filter.folderId = source.slice(7)
  if (Number(days)) {
    const start = new Date()
    start.setHours(0, 0, 0, 0)
    filter.since = start.setDate(start.getDate() - Number(days) + 1)
  }
  return filter
}

function highlight(value: string, term: string) {
  const start = term ? value.toLowerCase().indexOf(term.toLowerCase()) : -1
  if (start < 0) return value
  const end = start + term.length
  return <>{value.slice(0, start)}<mark>{value.slice(start, end)}</mark>{value.slice(end)}</>
}

function Preview({ hit, open }: { hit: SearchHit; open: (item: SearchHit, newTab: boolean) => void }) {
  const [text, setText] = useState('')
  useEffect(() => {
    let active = true
    setText('')
    const timer = window.setTimeout(() => {
      void invoke<string>('search_preview', { note: hit, term: hit.term, draft: !!hit.draft })
        .then((value) => { if (active) setText(value || '') })
        .catch((e) => { if (active) setText(String(e)) })
    }, 130)
    return () => { active = false; clearTimeout(timer) }
  }, [hit])
  return (
    <aside className="search-preview">
      <h3>{highlight(hit.title, hit.term)}</h3>
      <small>{hit.location}</small>
      {!!hit.updatedAt && <small>{new Date(hit.updatedAt).toLocaleString('zh-CN')} 修改</small>}
      {hit.image && <p>图片文字　{highlight(hit.snippet, hit.term)}</p>}
      <div>{highlight(text || hit.snippet, hit.term)}</div>
      <button onClick={() => open(hit, true)}>在新标签页打开　⌘ ↩</button>
    </aside>
  )
}

export default function SearchCenter(props: Props) {
  const input = useRef<HTMLInputElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const inFlight = useRef<Promise<void>>()
  const recent = history.useValue()
  const enhanced = enhancedSearch.useValue()
  const status = useStatus(enhanced)
  const [request, setRequest] = useState<Request>(() => ({
    query: '', page: 0, composing: false, source: preferences.get().scope, field: 'all', sort: 'relevance', days: '0',
  }))
  const { query, page, composing } = request
  const [response, setResponse] = useState<{ request: Request; hits: SearchHit[]; error?: string }>()
  const [selected, setSelected] = useState(-1)
  const [help, setHelp] = useState(false)
  const [multi, setMulti] = useState(false)
  const [checked, setChecked] = useState<Map<string, Note>>(new Map())
  const [selecting, setSelecting] = useState(false)
  const hits = response?.request === request ? response.hits : []
  const preview = hits[Math.max(0, selected)]

  function commit() {
    const query = input.current?.value.trim() ?? ''
    setRequest((prev) => !prev.composing && query === prev.query ? prev : { ...prev, query, page: 0, composing: false })
  }
  function filter(patch: Partial<Request>) {
    setRequest({ ...request, ...patch, page: 0 })
  }
  useLayoutEffect(() => {
    const field = input.current
    if (!field) return
    field.focus()
    field.addEventListener('change', commit)
    return () => field.removeEventListener('change', commit)
  }, [])
  useLayoutEffect(() => {
    setSelected(-1)
    if (!query || composing) return
    let active = true
    function load() {
      if (!active) return
      inFlight.current = searchNotes(query, page * pageSize, resolve(request, props))
        .then((hits) => {
          if (!active) return
          setResponse({ request, hits })
          if (list.current) list.current.scrollTop = 0
        })
        .catch((error) => {
          if (active) setResponse({ request, hits: [], error: String(error) })
        })
        .finally(() => { inFlight.current = undefined })
    }
    // Legacy IPC has no cancellation. The new backend cancels older scans.
    if (inFlight.current && !enhanced) void inFlight.current.then(load)
    else load()
    return () => { active = false }
  }, [request, enhanced])

  function open(hit: SearchHit, newTab: boolean) {
    if (multi) {
      const key = noteKey(hit)
      const next = new Map(checked)
      if (next.has(key)) next.delete(key)
      else next.set(key, hit)
      setChecked(next)
      return
    }
    if (preferences.get().history && query) remember([query, ...recent.filter((item) => item !== query)])
    props.onOpen(hit, newTab, { term: hit.term, draft: hit.draft, image: hit.image })
  }
  async function selectAll() {
    setSelecting(true)
    try {
      const items = await searchNotes(query, 0, { ...resolve(request, props), all: true })
      setChecked(new Map(items.map((item) => [noteKey(item), item])))
    } catch (error) {
      props.onFail(error)
    } finally {
      setSelecting(false)
    }
  }
  function navigate(e: React.KeyboardEvent<HTMLInputElement>) {
    if (composing || e.nativeEvent.isComposing || e.keyCode === 229 || !hits.length) return
    if (e.key === 'Enter') open(preview, e.metaKey)
    else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const index = Math.max(0, Math.min(hits.length - 1, selected + (e.key === 'ArrowDown' ? 1 : -1)))
      setSelected(index)
      list.current?.children[index]?.scrollIntoView({ block: 'nearest' })
    } else return
    e.preventDefault()
  }
  function placeholder() {
    if (composing) return '输入中…'
    if (!query) return enhanced ? '输入关键词，搜索标题、正文、附件和图片文字' : '输入关键词，搜索全部知识库'
    if (response?.request !== request) return '正在搜索…'
    if (response.error) return response.error
    if (page) return '已到最后一页'
    return '未找到相关文档'
  }
  return (
    <>
      <div className="search">
        <Search size={17} />
        <input ref={input} aria-label="搜索全部知识库" placeholder="搜索标题、正文或附件名"
          onCompositionStart={() => setRequest((prev) => ({ ...prev, composing: true }))}
          onCompositionEnd={commit}
          onInput={(e) => { if (!composing && !(e.nativeEvent as InputEvent).isComposing) commit() }}
          onKeyDown={navigate}
        />
        {enhanced && <button aria-label="搜索语法" title="搜索语法" aria-pressed={help} onClick={() => setHelp(!help)}>
          <CircleHelp size={16} />
        </button>}
      </div>
      {enhanced && <div className="search-filters">
        <select aria-label="搜索范围" value={request.source} onChange={(e) => filter({ source: e.target.value })}>
          {options(scopes)}
          {props.current?.path?.includes('/') && <option value="directory">当前目录及子目录</option>}
          {!!props.books.length && <optgroup label="知识库">
            {props.books.map((book) => <option key={book.id} value={'book:' + book.id}>{book.name}</option>)}
          </optgroup>}
          {!!props.folders.length && <optgroup label="文件夹">
            {props.folders.map((root) => <option key={root.id} value={'folder:' + root.id}>{root.name}</option>)}
          </optgroup>}
        </select>
        <select aria-label="搜索字段" value={request.field} onChange={(e) => filter({ field: e.target.value })}>{options(fields)}</select>
        <select aria-label="修改时间" value={request.days} onChange={(e) => filter({ days: e.target.value })}>{options(times)}</select>
        <select aria-label="排序方式" value={request.sort} onChange={(e) => filter({ sort: e.target.value })}>{options(sort)}</select>
        <button aria-pressed={multi} onClick={() => { setMulti(!multi); setChecked(new Map()) }}>{multi ? '取消多选' : '多选'}</button>
      </div>}
      {help && <p className="search-help">空格同时匹配多个词，双引号精确匹配，减号排除。标题支持拼音首字母。<br />
        MySQL 索引　“联合索引”　数据库 -Oracle　title:装修　content:衣柜　path:工作/项目<br />
        file:合同　ocr:订单编号　after:2026-01-01　before:2026-05-01　type:md　type:draft
      </p>}
      {request.field === 'ocr' && !preferences.get().ocr && <p>在设置中开启「离线识别图片文字」后即可搜索本地图片。</p>}
      {status?.running && <small className="search-progress">正在建立索引，已检查 {status.done} 篇。完成前部分内容可能尚未出现在结果中。</small>}
      {multi && <div className="search-selection">
        <button disabled={!hits.length || selecting} onClick={selectAll}>{selecting ? '正在选择…' : '全选搜索结果'}</button>
        <button disabled={!checked.size} onClick={() => setChecked(new Map())}>清除选择</button>
        <button disabled={!checked.size || selecting} onClick={() => { props.onClose?.(); openBatch([...checked.values()]) }}>批量管理（{checked.size}）</button>
      </div>}
      <div className="search-results">
        <div ref={list} className="list">
          {!hits.length && <p role="status" className="placeholder">{placeholder()}</p>}
          {!query && !composing && recent.length > 0 && <div className="search-history">
            <div><small>最近搜索</small><button onClick={() => remember([])}>清空历史</button></div>
            {recent.map((term) => <div key={term}>
              <button onClick={() => { if (input.current) { input.current.value = term; input.current.focus(); commit() } }}>
                <History size={14} /> {term}
              </button>
              <button aria-label={'移除搜索记录 ' + term} onClick={() => remember(recent.filter((item) => item !== term))}><X size={14} /></button>
            </div>)}
          </div>}
          {hits.map((hit, index) => <div key={noteKey(hit)} className={selected === index ? 'row highlighted' : 'row'}>
            {multi && <input type="checkbox" aria-label={'选择 ' + hit.title} checked={checked.has(noteKey(hit))} onChange={() => open(hit, false)} />}
            <button className="entry" onClick={(e) => open(hit, e.metaKey)} onMouseEnter={() => setSelected(index)}>
              {hit.folderId ? <Folder size={16} /> : <BookOpen size={16} />}
              <span className="details">
                <span>{hit.draft && <small>草稿　</small>}{highlight(hit.title || '未命名文档', hit.term)}</span>
                <small>{hit.matched && hit.matched + ' · '}{highlight(hit.location, hit.term)}</small>
                {hit.snippet && <small className="snippet">{highlight(hit.snippet, hit.term)}</small>}
              </span>
            </button>
          </div>)}
        </div>
        {enhanced && preview && !multi && <Preview hit={preview} open={open} />}
      </div>
      {(page > 0 || hits.length === pageSize) && <footer>
        <button disabled={!page} onClick={() => setRequest({ ...request, page: page - 1 })}>上一页</button>
        第 {page + 1} 页
        <button disabled={hits.length < pageSize} onClick={() => setRequest({ ...request, page: page + 1 })}>下一页</button>
      </footer>}
    </>
  )
}

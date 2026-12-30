import React, { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import {
  ArrowUpRight, ChevronLeft, ChevronRight, CircleHelp, FileText, FileType, Link2Off,
  LocateFixed, MousePointerClick, RefreshCw, Undo2, X,
} from 'lucide-react'
import { currentNote, noteKey, openNote, type Note, type NoteLocation, type OpenMode } from '../note'
import { headingOf, modeFor, type Reference } from '../references'
import { displayRef } from './ReferencesPicker'
import KnowledgeGraph, { DocMark } from './KnowledgeGraph'
import './KnowledgeNetwork.css'

interface Page {
  entries: Reference[]
  total: number
  page: number
  pages: number
}
interface Network {
  incoming: Page
  outgoing: Page
  origin: string
  updatedAt?: number
  scanning: boolean
  error?: string
}
interface Props {
  source: Note
  returnFocus: HTMLElement | null
  flush: () => Promise<unknown>
  navigate: (note: Note) => Promise<void>
  onClose: () => void
}
type Direction = 'incoming' | 'outgoing'
type Open = (note: Note, mode?: OpenMode, location?: NoteLocation) => void
const empty: Reference[] = []
const firstPage = { incoming: 0, outgoing: 0 }

function useNetwork(source: Note, flush: Props['flush']) {
  const [hub, setHub] = useState(source)
  const [selected, setSelected] = useState(source)
  const [pages, setPages] = useState(firstPage)
  const [graph, setGraph] = useState<Network>()
  const [data, setData] = useState<Network>()
  const [error, setError] = useState('')
  const [saveError, setSaveError] = useState('')
  const [generation, refresh] = useState(0)
  const atHub = noteKey(hub) === noteKey(selected)

  useEffect(() => {
    window.dispatchEvent(new Event('qimo-links-started'))
    const reload = () => refresh((value) => value + 1)
    window.addEventListener('qimo-reference-refresh', reload)
    // An open editor may still have an autosave queued. The save event
    // refreshes the affected note without forcing a full index rebuild.
    void flush().catch((reason) => setSaveError('保存失败，当前链接可能尚未更新。' + String(reason)))
    return () => window.removeEventListener('qimo-reference-refresh', reload)
  }, [flush])

  useEffect(() => {
    let active = true
    let timer = 0
    async function load() {
      try {
        const result = await invoke<Network>('get_references', {
          source: selected, incomingPage: pages.incoming, outgoingPage: pages.outgoing,
        })
        if (!active) return
        setData(result)
        if (atHub) setGraph(result)
        setError(result.error || '')
        if (result.scanning) timer = window.setTimeout(load, 650)
      } catch (reason) {
        if (active) setError(String(reason))
      }
    }
    void load()
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [selected, pages, atHub, generation])

  function select(note: Note) {
    if (noteKey(selected) === noteKey(note)) return
    const back = noteKey(note) === noteKey(hub) ? graph : undefined
    setPages(back ? { incoming: back.incoming.page, outgoing: back.outgoing.page } : firstPage)
    setSelected(note)
    setData(back)
    setError('')
  }

  function center(note: Note) {
    setHub(note)
    setGraph(noteKey(note) === noteKey(selected) ? data : undefined)
    select(note)
  }

  async function recheck() {
    try {
      await invoke('reference_changed', { source: null })
      refresh((value) => value + 1)
    } catch (reason) {
      setError(String(reason))
    }
  }

  return {
    hub, selected, atHub, data, graph, error: error || saveError, select, center, recheck,
    turn: (direction: Direction, page: number) => setPages({ ...pages, [direction]: page }),
  }
}

export default function KnowledgeNetwork({ source, returnFocus, flush, navigate, onClose }: Props) {
  const { hub, selected, atHub, data, graph, error, select, center, recheck, turn } = useNetwork(source, flush)
  const [direction, setDirection] = useState<Direction>('incoming')
  const [help, setHelp] = useState(false)
  const dialog = useRef<HTMLDivElement>(null)
  const page = data?.[direction]
  const incoming = direction === 'incoming'
  const loading = !error && (!data || data.scanning)
  const updated = data?.updatedAt ? new Date(data.updatedAt) : undefined

  useEffect(() => {
    dialog.current?.focus({ preventScroll: true })
    return () => {
      const target = returnFocus?.isConnected && !returnFocus.closest('[inert]')
        ? returnFocus
        : document.querySelector<HTMLElement>('.knowledge-button')
      target?.focus({ preventScroll: true })
    }
  }, [returnFocus])

  const open: Open = (note, mode = 'current', location) => {
    if (mode !== 'background') onClose()
    openNote(note, mode, location)
  }
  async function repair(entry: Reference) {
    onClose()
    if (noteKey(source) !== noteKey(selected)) await navigate(selected)
    const active = currentNote.get()
    if (active && noteKey(active) === noteKey(selected))
      window.dispatchEvent(new CustomEvent('qimo-repair-link', { detail: entry }))
  }

  function keydown(event: React.KeyboardEvent) {
    if (event.key === 'Escape' && help) setHelp(false)
    if (event.key !== 'Tab') return
    const buttons = event.currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled')
    const first = buttons[0]
    const last = buttons[buttons.length - 1]
    if (event.shiftKey && (event.target === first || event.target === dialog.current)) {
      last?.focus()
      event.preventDefault()
    } else if (!event.shiftKey && event.target === last) {
      first?.focus()
      event.preventDefault()
    }
  }

  return (
    <div className="network-shade" onClick={(event) => {
      if (event.target === event.currentTarget) onClose()
    }}>
      <div className="knowledge-network" role="dialog" aria-modal="true" aria-label="知识网络"
        ref={dialog} tabIndex={-1} onKeyDown={keydown}>
        <button className="small-button network-close" aria-label="关闭知识网络" title="关闭知识网络" onClick={onClose}>
          <X />
        </button>
        <div className="network-stage">
          <KnowledgeGraph
            key={noteKey(hub)}
            center={hub}
            selected={selected}
            incoming={graph?.incoming.entries ?? empty}
            outgoing={graph?.outgoing.entries ?? empty}
            onSelect={select}
            onOpen={open}
          />
          {noteKey(hub) !== noteKey(source) && (
            <button className="small-button network-back" onClick={() => center(source)}><Undo2 />返回当前文档</button>
          )}
          <div className="network-guide">
            <span><MousePointerClick />双击打开</span>
            <button aria-expanded={help} onClick={() => setHelp(!help)}><CircleHelp />帮助文档</button>
          </div>
          {help && (
            <div className="network-help">
              <strong>使用知识网络</strong>
              <p>单击节点查看文档信息，双击或按回车打开文档。点击定位图标可以将选中的文档设为中心。</p>
              <p>箭头指向被引用的文档。同一文档的多处引用合并显示为一个节点，右侧按引用次数统计。</p>
              <p>拖动空白处平移，滚轮缩放。翻页查看其余引用，按 Esc 关闭。</p>
            </div>
          )}
        </div>
        <aside className="references" aria-label="文档关联">
          <section className="network-info">
            <header>
              <span><DocMark /></span>
              <strong title={selected.title}>{selected.title}</strong>
              {!atHub && (
                <button className="small-button" title="以此文档为中心" aria-label="以此文档为中心" onClick={() => center(selected)}>
                  <LocateFixed />
                </button>
              )}
            </header>
            <dl>
              <dt>{selected.folderId ? '文件夹' : '知识库'}</dt>
              <dd title={data?.origin}>{data?.origin || selected.subtitle?.split('/')[0] || '—'}</dd>
              <dt>更新时间</dt>
              <dd title={updated?.toLocaleString('zh-CN')}>{updated ? formatTime(updated) : '—'}</dd>
            </dl>
          </section>
          <section className="network-relations">
            <div className="reference-switch" role="group" aria-label="链接方向"
              data-compact={data && Math.max(data.incoming.total, data.outgoing.total) > 999 || undefined}>
              <button aria-pressed={incoming} onClick={() => setDirection('incoming')}>被引用({data?.incoming.total ?? '…'})</button>
              <button aria-pressed={!incoming} onClick={() => setDirection('outgoing')}>引用了({data?.outgoing.total ?? '…'})</button>
              <button className="small-button" title="重新检查链接" aria-label="重新检查链接" disabled={loading} onClick={recheck}>
                <RefreshCw />
              </button>
            </div>
            {error && <p role="alert">{error}</p>}
            {loading && <p role="status">正在检查链接…</p>}
            {!error && !loading && !page?.total && <EmptyLinks incoming={incoming} />}
            {!!page?.total && (
              <div className="reference-list" key={noteKey(selected) + direction + page.page}>
                {page.entries.map((entry, index) => (
                  <ReferenceRow key={index} entry={entry} incoming={incoming} scanning={!!data?.scanning}
                    onOpen={open} onRepair={repair} />
                ))}
              </div>
            )}
            {page && page.pages > 1 && (
              <footer>
                <button className="small-button" aria-label="上一页" disabled={page.page === 0}
                  onClick={() => turn(direction, page.page - 1)}><ChevronLeft /></button>
                <span>{page.page + 1} / {page.pages}</span>
                <button className="small-button" aria-label="下一页" disabled={page.page + 1 >= page.pages}
                  onClick={() => turn(direction, page.page + 1)}><ChevronRight /></button>
              </footer>
            )}
          </section>
        </aside>
      </div>
    </div>
  )
}

function formatTime(date: Date) {
  const two = (number: number) => String(number).padStart(2, '0')
  const year = date.getFullYear()
  return (year === new Date().getFullYear() ? '' : year + '-') +
    two(date.getMonth() + 1) + '-' + two(date.getDate()) + ' ' + two(date.getHours()) + ':' + two(date.getMinutes())
}

function EmptyLinks({ incoming }: { incoming: boolean }) {
  return (
    <div className="reference-empty">
      <svg viewBox="0 0 88 68" fill="none" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <ellipse cx="43" cy="59" rx="32" ry="4" fill="var(--hover)" />
        <path d="M31 11 67 7 60 49 25 54Z" stroke="#ebcd86" fill="var(--paper)" />
        <path d="M23 17 57 13 51 56 17 59Z" stroke="#96b6a4" fill="var(--paper)" />
        <path d="M29 24 48 22M28 30 42 28M27 36 38 35" stroke="#bdd4c8" />
        <path d="M72 17 77 14M72 25l6 1M12 37l-4 3" stroke="#ebcd86" />
        <path d="M33 45q-4 7 1 3t6-5q3-1 0 5l5-3" stroke="#96b6a4" />
      </svg>
      <p>{incoming ? '本文档暂未被其他文档引用' : '本文档暂未引用其他文档'}</p>
    </div>
  )
}

function ReferenceRow({ entry, incoming, scanning, onOpen, onRepair }: {
  entry: Reference
  incoming: boolean
  scanning: boolean
  onOpen: Open
  onRepair: (entry: Reference) => void
}) {
  const { target, title, label, href, draft } = entry
  const name = title || label || displayRef(href)
  const heading = incoming ? undefined : headingOf(href)
  const location = incoming ? { query: label, draft } : { heading, draft }
  const detail = [
    target?.path || '知识库',
    label && label !== name && label !== heading ? label : '',
    heading && '#' + heading,
  ].filter(Boolean).join(' · ')
  const note = target && { ...target, title: name }
  const Icon = !target ? Link2Off : target.folderId ? FileType : FileText
  const status = scanning ? '正在检查链接' : '链接失效 · 点击修复'

  return (
    <div className="reference-item">
      <button
        className="reference-main"
        data-broken={!target && !scanning || undefined}
        disabled={!target && scanning}
        title={target ? name + '\n' + detail : displayRef(href) + '\n' + status}
        onClick={(event) => note ? onOpen(note, modeFor(event), location) : onRepair(entry)}
      >
        <Icon size={16} aria-hidden="true" />
        <span className="reference-copy">
          <strong>{name}</strong>
          <small>{target ? detail : status}</small>
        </span>
        {draft && <span className="reference-draft">草稿</span>}
      </button>
      {note && (
        <button
          className="small-button reference-open"
          title="在新标签页打开"
          aria-label={'在新标签页打开 ' + name}
          onClick={() => onOpen(note, 'new', location)}
        >
          <ArrowUpRight />
        </button>
      )}
    </div>
  )
}

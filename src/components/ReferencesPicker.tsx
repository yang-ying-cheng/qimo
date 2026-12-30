import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ChevronRight, FilePlus2, FileText, FileType, Link2, Search, X } from 'lucide-react'
import { currentNote, noteKey, type Note, type NoteRef } from '../note'
import type { Insertion, Reference } from '../references'

type Hit = Note & { location: string }
export type Tools = {
  onCreate: (title: string, source: NoteRef) => Promise<NoteRef>
  flush: () => Promise<unknown>
}
export type Request = { source: Note; insertion?: Insertion; repair?: Reference }

export function displayRef(href: string) {
  const path = href.replace(/^(?:qimo:\/\/|https:\/\/qimo\.invalid\/)(?:wiki\/|files\/[^/]+\/|documents\/)/, '')
  try {
    return decodeURIComponent(path)
  } catch {
    return path
  }
}

export default function Picker({ request, close, onCreate, flush }: Tools & { request: Request; close: () => void }) {
  const { source, insertion, repair } = request
  const [query, setQuery] = useState('')
  const [alias, setAlias] = useState(insertion?.selected || '')
  const [hits, setHits] = useState<Hit[]>([])
  const [headings, setHeadings] = useState<string[]>([])
  const [chosen, setChosen] = useState<Hit>()
  const [active, setActive] = useState(0)
  const [error, setError] = useState('')
  const [waiting, setWaiting] = useState(false)
  const [busy, setBusy] = useState(false)
  const container = useRef<HTMLDivElement>(null)
  const field = useRef<HTMLInputElement>(null)
  const [destination, suppliedAlias] = query.replace(/\]\]$/, '').split('|', 2)
  const [filter, section] = destination.split('#', 2)
  const title = filter.trim()
  const create = !chosen && title && !hits.some((hit) => hit.title === title)
  const sections = chosen ? ['', ...headings.filter((h) => h.toLowerCase().includes((section || '').toLowerCase()))] : []
  const count = chosen ? sections.length : hits.length + Number(!!create)

  useEffect(() => {
    const dismiss = (event: MouseEvent) => {
      if (!busy && !container.current?.contains(event.target as Node)) close()
    }
    document.addEventListener('mousedown', dismiss, true)
    return () => document.removeEventListener('mousedown', dismiss, true)
  }, [busy, close])

  useEffect(() => {
    let valid = true
    setError('')
    setActive(0)
    setWaiting(true)
    if (chosen) {
      setHeadings([])
      invoke<string[]>('reference_headings', { source: chosen })
        .then((result) => { if (valid) setHeadings(result) })
        .catch((e) => { if (valid) setError(String(e)) })
        .finally(() => { if (valid) setWaiting(false) })
      return () => { valid = false }
    }
    const timer = window.setTimeout(() => {
      invoke<Hit[]>('search_notes', {
        query: title, offset: 0, filter: { field: 'title', scope: 'all', sort: 'relevance', purpose: 'links' },
      })
        .then((result) => { if (valid) setHits(result) })
        .catch((e) => { if (valid) setError(String(e)) })
        .finally(() => { if (valid) setWaiting(false) })
    }, title ? 100 : 0)
    return () => {
      valid = false
      clearTimeout(timer)
    }
  }, [title, chosen])

  useLayoutEffect(() => {
    container.current?.querySelector('.reference-options [aria-selected=true]')?.scrollIntoView({ block: 'nearest' })
  }, [active])

  function chooseHeading(hit: Hit) {
    setChosen(hit)
    setQuery(hit.title + '#')
    field.current?.focus()
  }

  function cancel() {
    close()
    insertion?.restore()
  }

  async function choose(index: number) {
    if (busy || waiting || index >= count || index < 0) return
    setBusy(true)
    try {
      const hit = chosen || hits[index]
      const target = hit || await onCreate(title, source)
      const current = currentNote.get()
      if (!current || noteKey(current) !== noteKey(source)) throw new Error('当前文档已切换')
      if (repair) {
        await flush()
        await invoke('repair_reference', { source, href: repair.href, to: target })
        window.dispatchEvent(new CustomEvent('qimo-reload-note', { detail: source }))
        window.dispatchEvent(new Event('qimo-reference-refresh'))
      } else if (insertion) {
        const heading = chosen ? sections[index] : section?.trim() || ''
        const name = hit?.title || title
        insertion.insert(source, target, alias.trim() || suppliedAlias?.trim() || (heading ? name + ' · ' + heading : name), heading)
      }
      close()
    } catch (reason) {
      setBusy(false)
      setError(String(reason))
    }
  }

  const rect = insertion?.bounds
  const nearCaret = rect && rect.height < 90
  const style = nearCaret ? {
    left: Math.max(12, Math.min(innerWidth - 398, rect.left)),
    top: Math.max(10, Math.min(innerHeight - 405, rect.bottom + 6)),
  } : undefined
  return <div className={'reference-picker' + (nearCaret ? '' : ' centered')} role="dialog"
    aria-label={repair ? '修复文档链接' : '插入文档链接'} ref={container} style={style}
    onKeyDown={(e) => {
      if (e.nativeEvent.isComposing || e.keyCode === 229) return
      e.stopPropagation()
      if (e.key === 'Escape') { if (!busy) cancel() }
      else if (e.key === 'Enter' && !(e.target instanceof HTMLButtonElement)) void choose(active)
      else if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && count)
        setActive((active + (e.key === 'ArrowDown' ? 1 : count - 1)) % count)
      else return
      e.preventDefault()
    }}>
    <header>
      <strong>{repair ? '修复文档链接' : '插入文档链接'}</strong>
      <button className="small-button" aria-label={repair ? '取消修复' : '取消插入'} disabled={busy} onClick={cancel}>
        <X />
      </button>
    </header>
    {repair && <p>更改本文中指向「{displayRef(repair.href)}」的链接，保留显示文字。</p>}
    <label className="reference-field">
      <Search size={16} aria-hidden="true" />
      <input ref={field} autoFocus aria-label="搜索链接目标" placeholder="搜索文档，或输入 标题#章节|别名" value={query}
        onChange={(e) => {
          const value = e.target.value
          setQuery(value)
          setActive(0)
          if (chosen && !value.startsWith(chosen.title + '#')) setChosen(undefined)
        }} />
    </label>
    {!repair && (
      <label className="reference-field">
        <Link2 size={16} aria-hidden="true" />
        <input aria-label="链接文字" value={alias} placeholder="链接文字，默认使用文档标题" onChange={(e) => setAlias(e.target.value)} />
      </label>
    )}
    {error && <p role="alert">{error}</p>}
    <div className="reference-options" role="listbox" aria-label="文档链接目标">
      {waiting ? <p>正在查找…</p> : chosen ? sections.map((heading, i) =>
        <button role="option" key={i} aria-selected={i === active} disabled={busy}
          onClick={() => void choose(i)}>{heading ? '# ' + heading : '文档开头'}</button>
      ) : <>
        {hits.map((hit, i) =>
          <div key={noteKey(hit)} className="reference-item">
            <button className="reference-main" role="option" aria-selected={i === active} disabled={busy} onClick={() => void choose(i)}>
              {hit.folderId ? <FileType size={16} /> : <FileText size={16} />}
              <span className="reference-copy">
                <strong title={hit.title}>{hit.title}</strong>
                <small title={hit.location || hit.path}>{hit.location || hit.path || '知识库'}</small>
              </span>
            </button>
            {!repair && <button className="small-button" disabled={busy} title="链接到标题" aria-label={'选择标题 ' + hit.title} onClick={() => chooseHeading(hit)}>
              <ChevronRight size={16} />
            </button>}
          </div>)}
        {create && <button role="option" aria-selected={active === hits.length} disabled={busy} onClick={() => void choose(hits.length)}>
          <FilePlus2 size={15} />新建「{title}」并链接
        </button>}
        {!count && <p>输入标题查找或新建文档</p>}
      </>}
    </div>
  </div>
}

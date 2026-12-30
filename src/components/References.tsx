import React, { useEffect, useState } from 'react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { X } from 'lucide-react'
import { currentNote, noteKey, type NoteRef } from '../note'
import {
  followReference, headingOf, insertionPoint, linkedElement, lookupReference,
  modeFor, type Reference,
} from '../references'
import './References.css'

import Picker, { displayRef, type Request, type Tools } from './ReferencesPicker'

let indexStarted = false
const notify = () => window.dispatchEvent(new Event('qimo-reference-refresh'))

type Preview = { title: string; text: string; left: number; top: number }

export function ReferenceTools(props: Tools) {
  const note = currentNote.useValue()
  const key = note && noteKey(note)
  const [request, setRequest] = useState<Request>()
  const [preview, setPreview] = useState<Preview>()
  const [error, setError] = useState('')
  useEffect(() => {
    type Change = { folderId?: string; paths?: string[]; id?: number }
    // Watchers, batch jobs and saves can report the same edit. Only submit
    // the final version, and keep the index dormant until it is opened.
    let timer = 0
    let rebuild = false
    let unlisten: Promise<() => void> | undefined
    const changes = new Map<string, NoteRef>()
    function queue(detail?: Change) {
      if (!indexStarted) return
      if (!rebuild) {
        if (detail?.id) changes.set('d:' + detail.id, { id: detail.id })
        else if (detail?.folderId && detail.paths?.length) {
          const folderId = detail.folderId
          for (const path of detail.paths) {
            if (/\.md$/i.test(path)) changes.set('f:' + folderId + '/' + path, { folderId, path })
            else if (!path.split('/').pop()?.includes('.')) rebuild = true
          }
        } else rebuild = true
        if (changes.size > 24) rebuild = true
        if (rebuild) changes.clear()
      }
      if (timer || (!changes.size && !rebuild)) return
      timer = window.setTimeout(async () => {
        timer = 0
        const pending = rebuild ? [null] : [...changes.values()]
        changes.clear()
        rebuild = false
        try {
          for (const source of pending) await invoke('reference_changed', { source })
          notify()
        } catch (reason) {
          setError('链接更新失败，请重新检查链接。' + String(reason))
        }
      }, 180)
    }
    function start() {
      indexStarted = true
      if (isTauri() && !unlisten) {
        unlisten = listen<Change>('qimo-index-change', ({ payload }) => queue(payload))
      }
    }
    function saved(event: Event) {
      const note = (event as CustomEvent<NoteRef>).detail
      queue(note.folderId ? { folderId: note.folderId, paths: [note.path] } : { id: note.id })
    }
    const changed = (event: Event) => queue((event as CustomEvent<Change>).detail)
    const batch = () => queue()
    if (indexStarted) start()
    window.addEventListener('qimo-links-started', start)
    window.addEventListener('qimo-index-change', changed)
    window.addEventListener('qimo-note-saved', saved)
    window.addEventListener('qimo-batch-changed', batch)
    return () => {
      clearTimeout(timer)
      void unlisten?.then((stop) => stop())
      window.removeEventListener('qimo-links-started', start)
      window.removeEventListener('qimo-index-change', changed)
      window.removeEventListener('qimo-note-saved', saved)
      window.removeEventListener('qimo-batch-changed', batch)
    }
  }, [])

  useEffect(() => {
    setRequest(undefined)
    setError('')
    setPreview(undefined)
    if (!key) return
    let timer = 0
    let frame = 0
    let hover: HTMLElement | undefined
    function insert(trigger = false) {
      const source = currentNote.get()
      if (!source) return
      const insertion = insertionPoint(trigger)
      if (insertion) setRequest({ source, insertion })
      else if (!trigger) setError('请先在正文中放置光标')
    }
    const fromToolbar = () => insert()
    function input(event: Event) {
      if (!(event instanceof InputEvent) || event.isComposing || !event.data?.endsWith('[')) return
      if (!(event.target instanceof HTMLElement) || !event.target.matches('.markdown-editor,.ne-engine[contenteditable=true]')) return
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(() => insert(true))
    }
    function repair(event: Event) {
      const source = currentNote.get()
      if (source) setRequest({ source, repair: (event as CustomEvent<Reference>).detail })
    }
    function hide() {
      if (!hover) return
      clearTimeout(timer)
      hover = undefined
      setPreview(undefined)
    }
    function over(event: PointerEvent) {
      if (event.buttons) return
      const ref = linkedElement(event.target)
      if (!ref || ref.link === hover || localStorage.getItem('linkPreview') === 'false') return
      const { link, href } = ref
      hide()
      hover = link
      timer = window.setTimeout(async () => {
        const source = currentNote.get()
        if (!source || hover !== link) return
        try {
          const { target, title, draft } = await lookupReference(source, href)
          if (hover !== link) return
          const text = target ? await invoke<string>('search_preview', { note: target, term: headingOf(href) || '', draft }) : '链接失效，点击后可修复'
          if (hover !== link || !link.isConnected) return
          const rect = link.getBoundingClientRect()
          setPreview({
            title: title || displayRef(href), text: text.slice(0, 290) || '暂无正文',
            left: Math.max(10, Math.min(innerWidth - 334, rect.left)),
            top: rect.bottom + 152 < innerHeight ? rect.bottom + 6 : Math.max(10, rect.top - 150),
          })
        } catch {
          if (hover === link) hide()
        }
      }, 370)
    }
    function leave(event: PointerEvent) {
      if (hover && !(event.relatedTarget instanceof Node && hover.contains(event.relatedTarget))) hide()
    }
    function click(event: MouseEvent) {
      const source = currentNote.get()
      if (!event.isTrusted || !source || modeFor(event) === 'current') return
      const ref = linkedElement(event.target)
      if (!ref) return
      event.preventDefault()
      event.stopImmediatePropagation()
      hide()
      void followReference(source, ref.href, modeFor(event)).catch((reason) => setError(String(reason)))
    }
    window.addEventListener('qimo-insert-link', fromToolbar)
    window.addEventListener('qimo-repair-link', repair)
    document.addEventListener('input', input, true)
    document.addEventListener('scroll', hide, true)
    document.addEventListener('pointerover', over)
    document.addEventListener('pointerout', leave)
    document.addEventListener('click', click, true)
    document.addEventListener('auxclick', click, true)
    return () => {
      clearTimeout(timer)
      cancelAnimationFrame(frame)
      window.removeEventListener('qimo-insert-link', fromToolbar)
      window.removeEventListener('qimo-repair-link', repair)
      document.removeEventListener('input', input, true)
      hover = undefined
      document.removeEventListener('scroll', hide, true)
      document.removeEventListener('pointerover', over)
      document.removeEventListener('pointerout', leave)
      document.removeEventListener('click', click, true)
      document.removeEventListener('auxclick', click, true)
    }
  }, [key])

  return <>
    {request && <Picker request={request} close={() => setRequest(undefined)} {...props} />}
    {preview && !request && <div className="reference-preview" role="tooltip" style={{ left: preview.left, top: preview.top }}>
      <strong>{preview.title}</strong><p>{preview.text}</p>
    </div>}
    {error && <button className="reference-error" onClick={() => setError('')}>{error}<X size={14} /></button>}
  </>
}

export function ReferenceSettings() {
  const [wiki, setWiki] = useState(() => localStorage.getItem('wikiLinks') === 'true')
  const [preview, setPreview] = useState(() => localStorage.getItem('linkPreview') !== 'false')
  return <section className="reference-settings">
    <h3>知识网络</h3>
    <label>Markdown 新链接格式
      <select aria-label="Markdown 新链接格式" value={wiki ? 'wiki' : 'markdown'} onChange={(e) => {
        setWiki(e.target.value === 'wiki')
        localStorage.setItem('wikiLinks', String(e.target.value === 'wiki'))
      }}>
        <option value="markdown">标准链接 [标题](相对路径)</option>
        <option value="wiki">WikiLink [[路径|标题]]</option>
      </select>
    </label>
    <label>悬停预览文档
      <input type="checkbox" checked={preview} onChange={(e) => {
        setPreview(e.target.checked)
        localStorage.setItem('linkPreview', String(e.target.checked))
      }} />
    </label>
  </section>
}

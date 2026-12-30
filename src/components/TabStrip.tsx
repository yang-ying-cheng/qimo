import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { ChevronDown, FileText, FileType, Pin, Plus, X } from 'lucide-react'
import type { Note } from '../note'
import { preferences } from '../preferences'
import { noteUrl } from '../references'
import { hint } from '../shortcuts'
import type { CloseGroup, Tab, Tabs } from '../tabs'
import './TabStrip.css'

interface Props {
  tabs: Tabs
  state: 'clean' | 'dirty' | 'failed'
  title?: string
  onActivate(tab: Tab): void
  onClose(key: string, group?: CloseGroup): void
  onNew(): void
  onReveal(note: Note): void
  notify(error: unknown): void
}

export default function TabStrip({ tabs, title, state, onActivate, onClose, onNew, onReveal, notify }: Props) {
  const { items, active } = tabs.state.useValue()
  const strip = useRef<HTMLDivElement>(null)
  const [menu, setMenu] = useState<{ key?: string; x: number; y: number }>()
  const [filter, setFilter] = useState('')
  const show = preferences.useValue().showSingle || items.length > 1 || !!items[0]?.pinned || !items[0]?.note
  useLayoutEffect(() => {
    if (show) strip.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [active, show])
  useEffect(() => {
    if (!menu) return
    function close(e: Event) {
      if (e instanceof KeyboardEvent ? e.key === 'Escape' : !(e.target as Element).closest('.tab-popup')) setMenu(undefined)
    }
    window.addEventListener('pointerdown', close, true)
    window.addEventListener('keydown', close)
    return () => {
      window.removeEventListener('pointerdown', close, true)
      window.removeEventListener('keydown', close)
    }
  }, [menu])
  if (!show || !items.length) return null
  const selected = menu?.key ? tabs.find(menu.key) : undefined
  function label(tab: Tab) {
    return (active === tab.key && title) || (tab.note ? tab.note.title || '未命名文档' : '新标签页')
  }
  function choose(action: () => void) {
    setMenu(undefined)
    action()
  }
  const matches = menu && !menu.key ? items.filter((tab) =>
    (label(tab) + ' ' + (tab.note?.subtitle || '')).toLowerCase().includes(filter.toLowerCase())) : []
  return (
    <div className="tab-strip" onDoubleClick={(e) => { if (e.target === strip.current) onNew() }}>
      <div ref={strip} role="tablist" aria-label="打开的文档" onWheel={(event) => {
        if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY
      }}>
        {items.map((tab) => {
          const { key, note } = tab
          const Icon = tab.pinned ? Pin : note?.folderId ? FileType : FileText
          const name = label(tab)
          return (
            <div key={key} className="window-tab" draggable
              title={[name, note?.subtitle].filter(Boolean).join('\n')}
              onDragStart={(e) => {
                e.dataTransfer.effectAllowed = 'move'
                e.dataTransfer.setData('application/x-qimo-tab', key)
              }}
              onDragOver={(e) => { if (e.dataTransfer.types.includes('application/x-qimo-tab')) e.preventDefault() }}
              onDrop={(e) => {
                e.preventDefault()
                tabs.reorder(e.dataTransfer.getData('application/x-qimo-tab'), key)
              }}
              onMouseDown={(e) => { if (e.button === 1) { e.preventDefault(); onClose(key) } }}
              onContextMenu={(e) => {
                e.preventDefault()
                setMenu({ key, x: Math.min(innerWidth - 204, e.clientX), y: Math.min(innerHeight - 300, e.clientY) })
              }}>
              <button role="tab" aria-selected={key === active} onMouseDown={(event) => {
                // Keep the editor selection available until the navigation snapshot.
                if (event.button === 0 && document.activeElement?.matches('input.page-title'))
                  event.preventDefault()
              }} onClick={() => onActivate(tab)}>
                <Icon size={14} />
                <span>{name}</span>
              </button>
              {key === active && state !== 'clean' && <i className={state} title={state === 'dirty' ? '正在保存' : '保存失败'} />}
              <button className="close-tab" aria-label={'关闭标签页 ' + name} onClick={() => onClose(key)}><X size={14} /></button>
            </div>
          )
        })}
      </div>
      <button aria-label="新建标签页" title={'新建标签页 ' + hint('new-tab')} onClick={onNew}><Plus size={16} /></button>
      <button aria-label="所有标签页" title="所有标签页" onClick={(e) => {
        setFilter('')
        setMenu({ x: e.currentTarget.getBoundingClientRect().right - 288, y: e.currentTarget.getBoundingClientRect().bottom })
      }}><ChevronDown size={16} /></button>
      {menu && (
        <div className="tab-popup" style={{ left: Math.max(4, menu.x), top: Math.max(4, menu.y) }}>
          {selected ? (
            <>
              <button onClick={() => choose(() => tabs.pin(selected.key))}>{selected.pinned ? '取消固定' : '固定标签页'}</button>
              {selected.note && <>
                <button onClick={() => choose(() => {
                  void navigator.clipboard.writeText(noteUrl(selected.note!)).then(() => notify('已复制文档链接'), notify)
                })}>复制文档链接</button>
                <button onClick={() => choose(() => onReveal(selected.note!))}>在目录中显示</button>
              </>}
              <hr />
              {([['one', '关闭标签页'], ['others', '关闭其他标签页'], ['right', '关闭右侧标签页'], ['all', '关闭全部未固定标签页']] as const)
                .map(([group, label]) => <button key={group} onClick={() => choose(() => onClose(selected.key, group))}>{label}</button>)}
            </>
          ) : (
            <div className="all-tabs">
              <input autoFocus value={filter} placeholder="筛选打开的标签页" onChange={(e) => setFilter(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Enter' && matches[0]) choose(() => onActivate(matches[0])) }} />
              {matches.map((tab) => (
                <button key={tab.key} aria-current={tab.key === active} onClick={() => choose(() => onActivate(tab))}>
                  <span>{label(tab)}</span><small>{tab.note?.subtitle}</small>
                </button>
              ))}
              {!matches.length && <small>没有匹配的标签页</small>}
            </div>
          )}
        </div>
      )}
    </div>
  )
}

import React, { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Crosshair, Minus, Plus } from 'lucide-react'
import { noteKey, type Note } from '../note'
import type { Reference } from '../references'

interface Props {
  center: Note
  selected: Note
  incoming: Reference[]
  outgoing: Reference[]
  onSelect: (note: Note) => void
  onOpen: (note: Note) => void
}

interface Vertex {
  note: Note
  incoming: boolean
  outgoing: boolean
}

function neighbors(center: string, incoming: Reference[], outgoing: Reference[]) {
  const nodes = new Map<string, Vertex>()
  function add(entry: Reference, direction: 'incoming' | 'outgoing') {
    if (!entry.target) return
    const key = noteKey(entry.target)
    if (key === center) return
    let node = nodes.get(key)
    if (!node) {
      const title = entry.title || entry.label || '未命名文档'
      node = { note: { ...entry.target, title }, incoming: false, outgoing: false }
      nodes.set(key, node)
    }
    node[direction] = true
  }
  incoming.forEach((entry) => add(entry, 'incoming'))
  outgoing.forEach((entry) => add(entry, 'outgoing'))
  return [...nodes.values()]
}

export function DocMark() {
  return (
    <svg viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
      <path d="M4 5h10M4 9h10M4 13h5" />
    </svg>
  )
}

export default function KnowledgeGraph({ center, selected, incoming, outgoing, onSelect, onOpen }: Props) {
  const canvas = useRef<HTMLDivElement>(null)
  const plane = useRef<HTMLDivElement>(null)
  const view = useRef({ x: 0, y: 0, scale: 1 })
  const drag = useRef<{ x: number; y: number }>()
  const [size, setSize] = useState({ width: 0, height: 0 })
  const key = noteKey(center)
  const nodes = useMemo(() => neighbors(key, incoming, outgoing), [key, incoming, outgoing])
  const radiusX = Math.min(size.width * 0.35, size.width / 2 - 64)
  const radiusY = size.height * 0.34
  const labelWidth = nodes.length > 8 ? Math.min(108, size.width / 7) : 124

  // Only transform the bounded graph plane while panning. The document and
  // the relationship list have no frame-by-frame state updates.
  function draw() {
    const { x, y, scale } = view.current
    if (plane.current) plane.current.style.transform = 'translate(' + x + 'px,' + y + 'px) scale(' + scale + ')'
  }
  function zoom(factor: number) {
    const old = view.current.scale
    const scale = Math.max(0.65, Math.min(2.5, old * factor))
    view.current.x *= scale / old
    view.current.y *= scale / old
    view.current.scale = scale
    draw()
  }
  function reset() {
    view.current = { x: 0, y: 0, scale: 1 }
    draw()
  }
  useLayoutEffect(() => {
    const element = canvas.current!
    const resize = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect
      setSize({ width, height })
      reset()
    })
    resize.observe(element)
    return () => resize.disconnect()
  }, [])

  function node(note: Note, left: number, top: number, kind: string) {
    const active = noteKey(note) === noteKey(selected)
    return (
      <button
        key={noteKey(note)}
        className={'network-node ' + kind}
        type="button"
        aria-pressed={active}
        title={note.title}
        style={{ left, top, width: kind === 'hub' ? 144 : labelWidth }}
        onClick={() => onSelect(note)}
        onDoubleClick={() => onOpen(note)}
        onKeyDown={(event) => {
          if (event.key === 'Enter') {
            event.preventDefault()
            onOpen(note)
          }
        }}
      >
        <span><DocMark /></span>
        <small>{note.title}</small>
      </button>
    )
  }

  const positions = nodes.map((item, i) => {
    const angle = ((i + 0.5) * 2 * Math.PI) / nodes.length
    const x = Math.cos(angle) * radiusX
    const y = Math.sin(angle) * radiusY
    const distance = Math.max(1, Math.hypot(x, y))
    return { ...item, x, y, dx: x / distance, dy: y / distance }
  })

  return (
    <>
      <div
        ref={canvas}
        className="network-canvas"
        role="group"
        aria-label="文档关系图"
        onWheel={(event) => zoom(Math.exp(-event.deltaY * 0.002))}
        onPointerDown={(event) => {
          if (event.button !== 0 || (event.target as Element).closest('button')) return
          drag.current = { x: event.clientX - view.current.x, y: event.clientY - view.current.y }
          event.currentTarget.setPointerCapture(event.pointerId)
        }}
        onPointerMove={(event) => {
          if (!drag.current) return
          view.current.x = event.clientX - drag.current.x
          view.current.y = event.clientY - drag.current.y
          draw()
        }}
        onLostPointerCapture={() => { drag.current = undefined }}
      >
        <div className="network-plane" ref={plane}>
          <svg width={size.width} height={size.height} aria-hidden="true">
            <defs>
              <marker id="network-arrow" markerWidth="8" markerHeight="8" refX="7" refY="4" orient="auto-start-reverse">
                <path d="M1 1 7 4 1 7" fill="none" stroke="currentColor" />
              </marker>
            </defs>
            <g transform={'translate(' + size.width / 2 + ',' + size.height / 2 + ')'}>
              {positions.map(({ note, incoming, outgoing, x, y, dx, dy }) => (
                <line key={noteKey(note)} x1={dx * 23} y1={dy * 23} x2={x - dx * 17} y2={y - dy * 17}
                  markerStart={incoming ? 'url(#network-arrow)' : undefined}
                  markerEnd={outgoing ? 'url(#network-arrow)' : undefined} />
              ))}
            </g>
          </svg>
          {node(center, size.width / 2, size.height / 2, 'hub')}
          {positions.map(({ note, x, y, incoming, outgoing }) =>
            node(note, size.width / 2 + x, size.height / 2 + y, incoming && outgoing ? 'mutual' : incoming ? 'incoming' : 'outgoing')
          )}
        </div>
      </div>
      {nodes.length > 0 && (
        <div className="network-zoom">
          <button className="small-button" title="缩小" aria-label="缩小" onClick={() => zoom(0.8)}><Minus /></button>
          <button className="small-button" title="重置视图" aria-label="重置视图" onClick={reset}><Crosshair /></button>
          <button className="small-button" title="放大" aria-label="放大" onClick={() => zoom(1.25)}><Plus /></button>
        </div>
      )}
    </>
  )
}

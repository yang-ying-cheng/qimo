import React, { useState } from 'react'
import { FileText, Folder } from 'lucide-react'
import type { Book, Doc } from '../types'
import { BranchIcon } from './TreeToggle'
import { useDestinationTree, useTreeWindow } from './useDocumentTree'

interface Props {
  doc: Doc
  books: Book[]
  busy: boolean
  onMove: (baseId: number, parentId: number | null) => void
  onCancel: () => void
  onFail: (error: unknown) => void
}

const height = 34

function Destinations({ baseId, sourceId, selected, onSelect, onFail }: {
  baseId: number
  sourceId: number
  selected: number | null
  onSelect: (doc: Doc | undefined) => void
  onFail: Props['onFail']
}) {
  const tree = useDestinationTree(baseId, onFail)
  const { viewport, start, end, setScrollTop } = useTreeWindow(tree, height)
  return (
    <div className="move-targets">
      <button aria-pressed={selected === null} onClick={() => onSelect(undefined)}>
        <Folder size={16} />根目录
      </button>
      <div ref={viewport} className="move-list" onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}>
        <div style={{ height: tree.rows.length * height, paddingTop: start * height, boxSizing: 'border-box' }}>
          {tree.rows.slice(start, end).map((row) => {
            if ('parent' in row)
              return (
                <button key={'more-' + row.parent} disabled={!row.failed} onClick={() => tree.loadMore(row.parent)}>
                  {row.failed ? '加载失败，点击重试' : '正在加载…'}
                </button>
              )
            const { doc, depth } = row
            const self = doc.id === sourceId
            return (
              <div className="move-row" key={doc.id} style={{ paddingLeft: Math.min(depth, 10) * 14 }}>
                {doc.hasChildren && !self ? (
                  <button
                    aria-label={(tree.isOpen(doc.id) ? '收起 ' : '展开 ') + doc.title}
                    aria-expanded={tree.isOpen(doc.id)}
                    onClick={() => tree.toggle(row)}
                  >
                    <BranchIcon expanded={tree.isOpen(doc.id)} />
                  </button>
                ) : <span />}
                <button title={doc.title} disabled={self} aria-pressed={selected === doc.id} onClick={() => onSelect(doc)}>
                  <FileText size={15} /><span className="crumb">{doc.title}</span>
                </button>
              </div>
            )
          })}
        </div>
      </div>
    </div>
  )
}

export default function MoveDocument({ doc, books, busy, onCancel, onMove, onFail }: Props) {
  const [baseId, setBaseId] = useState(doc.baseId)
  const [parent, setParent] = useState<Doc>()
  const parentId = parent?.id ?? null
  const same = baseId === doc.baseId && parentId === doc.parentId
  return (
    <div className="scrim" onClick={(event) => {
      if (event.target === event.currentTarget && !busy) onCancel()
    }}>
      <div className="confirm move-document" role="dialog" aria-modal="true" aria-label="移动文档" inert={busy ? '' : undefined}>
        <h3>移动文档</h3>
        <div className="crumb" title={doc.title}>{doc.title}{doc.hasChildren && '（含子文档）'}</div>
        <select
          autoFocus
          aria-label="目标知识库"
          value={baseId}
          onChange={(event) => {
            setBaseId(Number(event.target.value))
            setParent(undefined)
          }}
        >
          {books.map((book) => <option key={book.id} value={book.id}>{book.name}</option>)}
        </select>
        <Destinations
          key={baseId}
          baseId={baseId}
          sourceId={doc.id}
          selected={parentId}
          onSelect={setParent}
          onFail={onFail}
        />
        <footer>
          <span className="crumb" title={parent?.title}>移至 {parent?.title ?? '根目录'}</span>
          <button className="small-button" onClick={onCancel}>取消</button>
          <button className="primary" disabled={same || busy} onClick={() => onMove(baseId, parentId)}>
            移动到此处
          </button>
        </footer>
      </div>
    </div>
  )
}

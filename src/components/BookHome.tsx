import React, { useEffect, useLayoutEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ImagePlus, PencilLine, Plus } from 'lucide-react'
import type { OpenMode } from '../note'
import type { Book, Doc, HomeView } from '../types'
import BookIcon from './BookIcon'
import TreeToggle, { BranchIcon } from './TreeToggle'
import { useTreeWindow, type Directory } from './useDocumentTree'
import './BookHome.css'

interface Props {
  book: Book
  view: HomeView
  directory: Directory
  onOpen(doc: Doc, mode?: OpenMode): void
  onIcon(id: number): void
  onRename(book: Book): void
  onCreate(parent: null): void
}

type Overview = NonNullable<HomeView['overview']>

const rowHeight = 39
const number = new Intl.NumberFormat('zh-CN')
const two = (n: number) => String(n).padStart(2, '0')

function dateLabel(timestamp: number) {
  const d = new Date(timestamp)
  const year = d.getFullYear()
  const prefix = year === new Date().getFullYear() ? '' : year + '-'
  const day = two(d.getMonth() + 1) + '-' + two(d.getDate())
  return prefix + day + ' ' + two(d.getHours()) + ':' + two(d.getMinutes())
}

function BookStats({ baseId, view }: { baseId: number; view: HomeView }) {
  const [stats, setStats] = useState<Overview | null | undefined>(view.overview)
  const [retry, setRetry] = useState(0)

  useEffect(() => {
    if (view.overview) return
    let pending = true
    setStats(undefined)
    invoke<Overview | null>('book_overview', { baseId })
      .catch(() => null)
      .then((result) => {
        if (!pending) return
        if (result) view.overview = result
        setStats(result)
        pending = false
      })
    return () => {
      if (pending) void invoke('book_overview', { baseId: null }).catch(() => {})
      pending = false
    }
  }, [baseId, view, retry])

  if (stats === null)
    return (
      <button className="small-button retry-stats" onClick={() => setRetry(retry + 1)}>
        统计失败，点击重试
      </button>
    )
  if (!stats) return <span>正在统计…</span>
  return (
    <>
      <span>{number.format(stats.documents)} 篇文档</span>
      <span>{number.format(stats.characters)} 字</span>
      {!!stats.updatedAt && <span>最近更新于 {dateLabel(stats.updatedAt)}</span>}
    </>
  )
}

export default function BookHome({
  book,
  view,
  directory,
  onOpen,
  onIcon,
  onRename,
  onCreate,
}: Props) {
  const { rows, isOpen, toggle, loadMore } = directory
  const { viewport, start, end, setScrollTop } = useTreeWindow(directory, rowHeight)

  useLayoutEffect(() => {
    const el = viewport.current!
    el.scrollTop = view.scrollTop
    setScrollTop(el.scrollTop)
  }, [view, viewport, setScrollTop])

  return (
    <section className="book-home" aria-label="知识库首页">
      <div className="home-paper">
        <header className="home-heading">
          <button
            className="home-icon"
            title="更换知识库图标"
            aria-label="更换知识库图标"
            onClick={() => onIcon(book.id)}
          >
            <BookIcon book={book} size={56} />
            <ImagePlus size={20} />
          </button>
          <div className="home-info">
            <div className="home-name">
              <h1 title={book.name}>{book.name}</h1>
              <button
                className="small-button"
                onClick={() => onRename(book)}
                title="重命名知识库"
                aria-label="重命名知识库"
              >
                <PencilLine />
              </button>
            </div>
            <div className="book-stats">
              <BookStats baseId={book.id} view={view} />
            </div>
          </div>
          <button className="primary" onClick={() => onCreate(null)}>
            <Plus size={16} />
            新建文档
          </button>
        </header>
        <div className="catalog-heading">
          <h2>文档目录</h2>
          <TreeToggle tree={directory} />
          <span>更新时间</span>
        </div>
        <div
          ref={viewport}
          className="catalog"
          onScroll={(event) => {
            view.scrollTop = event.currentTarget.scrollTop
            setScrollTop(view.scrollTop)
          }}
        >
          {!rows.length && <div className="catalog-empty">还没有文档，点击「新建文档」开始写作。</div>}
          <div style={{ height: start * rowHeight }} />
          {rows.slice(start, end).map((row) => {
            const indent = Math.min(row.depth, 9) * 21
            if ('parent' in row)
              return (
                <button
                  className="small-button catalog-more"
                  key={'more-' + row.parent}
                  style={{ paddingLeft: indent + 26, height: rowHeight }}
                  disabled={row.loading}
                  onClick={() => void loadMore(row.parent)}
                >
                  {row.loading ? '加载中…' : row.failed ? '重新加载' : '加载更多'}
                </button>
              )
            const { doc } = row
            const title = doc.title || '未命名文档'
            const expanded = isOpen(doc.id)
            return (
              <div
                key={doc.id}
                className="catalog-row"
                style={{ paddingLeft: indent, height: rowHeight }}
              >
                {doc.hasChildren && (
                  <button
                    className="small-button catalog-arrow"
                    aria-expanded={expanded}
                    aria-label={(expanded ? '折叠 ' : '展开 ') + title}
                    onClick={() => toggle(row)}
                  >
                    <BranchIcon expanded={expanded} />
                  </button>
                )}
                <button className="catalog-link" title={title}
                  onClick={(event) => onOpen(doc, event.metaKey || event.detail > 1 ? 'new' : 'current')}
                  onAuxClick={(event) => { if (event.button === 1) onOpen(doc, 'background') }}
                >
                  <span>{title}</span>
                  {!!doc.updatedAt && <time>{dateLabel(doc.updatedAt)}</time>}
                </button>
              </div>
            )
          })}
          <div style={{ height: (rows.length - end) * rowHeight }} />
        </div>
      </div>
    </section>
  )
}

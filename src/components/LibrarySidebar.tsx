import React, { memo, useCallback, useLayoutEffect, useRef, useState } from 'react'
import {
  ArrowDown,
  ArrowUp,
  Check,
  ChevronsUpDown,
  Ellipsis,
  FileInput,
  FolderInput,
  House,
  ListChecks,
  Copy,
  SquareArrowOutUpRight,
  ImagePlus,
  PencilLine,
  Plus,
  Trash2,
} from 'lucide-react'
import { manageSelection } from '../batch'
import type { NoteRef, OpenMode } from '../note'
import { useBatchSelection } from './useBatchSelection'
import type { FolderNavigation } from '../folderTypes'
import type { Book, Doc, ExportFormat, Move, Panel, Workspace } from '../types'
import BookIcon from './BookIcon'
import BookShelf from './BookShelf'
import FolderTree from './FolderTree'
import TreeToggle, { BranchIcon } from './TreeToggle'
import { useTreeWindow, type Directory, type DocumentRow } from './useDocumentTree'
import { useLibraryMenu } from './useLibraryMenu'
import './LibrarySidebar.css'

interface Props {
  hasUpdate: boolean
  workspace: Workspace
  folders: FolderNavigation
  activeTitle: string
  activeId: number | null
  navigating: boolean
  visible: boolean
  onOpen: (doc: Doc, mode?: OpenMode) => void
  onSwitchBook: (id: number) => void
  onCreateBook: () => void
  onMoveBook: (id: number, position: number) => void
  onRenameBook: (book: Book) => void
  onExportBook: (book: Book, format: ExportFormat) => void
  onImportLakebook: () => void
  onDeleteBook: (book: Book) => void
  onCreateDoc: (parentId: number | null) => void
  onRenameDoc: (doc: Doc) => void
  onTrashDoc: (doc: Doc) => void
  onMoveDoc: (move: Move) => void
  onPanel: (name: Panel) => void
  home: boolean
  directory: Directory
  onHome: (id: number) => void
  onIcon: (id: number) => void
}

type Target = { id: number | null; parentId: number | null; side: 'before' | 'after' | 'inside' }
type Drag = { source: number; first: number; end: number; target?: Target }
const rowHeight = 32

function useDrag(
  branchEnd: (index: number) => number,
  closeMenu: () => void,
  move: Props['onMoveDoc'],
) {
  // Drop can arrive in the same task as dragover, before React has painted the target.
  const gesture = useRef<Drag>()
  const [drag, setDrag] = useState<Drag>()

  const start = useCallback(
    (event: React.DragEvent, doc: Doc, first: number) => {
      if (!event.dataTransfer) return
      closeMenu()
      gesture.current = { source: doc.id, first, end: branchEnd(first) }
      setDrag(gesture.current)
      event.dataTransfer.effectAllowed = 'move'
      event.dataTransfer.setData('application/x-qimo-document', String(doc.id))
    },
    [branchEnd, closeMenu],
  )

  const clear = useCallback(() => {
    const state = gesture.current
    if (!state?.target) return
    gesture.current = { ...state, target: undefined }
    setDrag(gesture.current)
  }, [])

  const over = useCallback(
    (event: React.DragEvent, doc: Doc | null, index = -1) => {
      const state = gesture.current
      if (!state || (index >= state.first && index < state.end)) return clear()
      event.preventDefault()
      const rect = event.currentTarget.getBoundingClientRect()
      const y = (event.clientY - rect.top) / rect.height
      const side = !doc ? 'inside' : y < 0.25 ? 'before' : y > 0.75 ? 'after' : 'inside'
      const id = doc?.id ?? null
      if (state.target?.id === id && state.target.side === side) return
      gesture.current = { ...state, target: { id, parentId: doc?.parentId ?? null, side } }
      setDrag(gesture.current)
    },
    [clear],
  )

  function end() {
    gesture.current = undefined
    setDrag(undefined)
  }

  function drop(event: React.DragEvent) {
    event.preventDefault()
    const state = gesture.current
    end()
    if (!state?.target) return
    const { id, parentId, side } = state.target
    if (side === 'inside' || id === null) move({ id: state.source, parentId: id })
    else
      move({
        id: state.source,
        parentId,
        ...(side === 'before' ? { beforeId: id } : { afterId: id }),
      })
  }

  return { drag, start, over, clear, end, drop }
}

interface RowProps {
  row: DocumentRow
  index: number
  title: string
  active: boolean
  expanded: boolean
  moving: boolean
  selected: boolean
  checked?: boolean
  choose: ReturnType<typeof useBatchSelection>['choose']
  side?: Target['side']
  onToggle: (row: DocumentRow) => void
  onOpen: Props['onOpen']
  onMenu: (event: React.MouseEvent<HTMLElement>, doc: Doc) => void
  onStart: ReturnType<typeof useDrag>['start']
  onOver: ReturnType<typeof useDrag>['over']
}

// Switching between documents should only redraw the two affected rows.
const TreeRow = memo(function TreeRow({
  row,
  index,
  title,
  active,
  expanded,
  moving,
  selected,
  checked,
  choose,
  side,
  onToggle,
  onOpen,
  onMenu,
  onStart,
  onOver,
}: RowProps) {
  const { doc, depth } = row
  const classes = ['row', active && 'active', moving && 'moving', selected && 'selected', side]
  return (
    <div
      className={classes.filter(Boolean).join(' ')}
      style={{ paddingLeft: Math.min(depth, 7) * 15 }}
      draggable
      onDragStart={(event) => onStart(event, doc, index)}
      onDragOver={(event) => onOver(event, doc, index)}
      onContextMenu={(event) => {
        event.preventDefault()
        onMenu(event, doc)
      }}
    >
      {doc.hasChildren ? (
        <button
          className="arrow"
          aria-expanded={expanded}
          aria-label={expanded ? '折叠子文档' : '展开子文档'}
          onClick={() => onToggle(row)}
        >
          <BranchIcon expanded={expanded} />
        </button>
      ) : (
        <span className="spacer" />
      )}
      <button
        className="document"
        aria-current={active ? 'page' : undefined}
        title={title}
        role={checked === undefined ? undefined : 'checkbox'}
        aria-checked={checked}
        onAuxClick={(event) => {
          if (event.button === 1 && checked === undefined) {
            event.preventDefault()
            onOpen(doc, 'background')
          }
        }}
        onClick={(event) => {
          if (checked !== undefined || event.shiftKey) void choose(doc, index, event.shiftKey)
          else onOpen(doc, event.metaKey || event.detail > 1 ? 'new' : 'current')
        }}
      >
        {checked !== undefined && <span className="batch-box" aria-hidden="true">{checked && <Check size={11} />}</span>}
        <span className="label">{title}</span>
      </button>
      <button
        className="more"
        aria-label={'更多操作 ' + title}
        aria-expanded={selected}
        title="更多操作"
        onClick={(event) => onMenu(event, doc)}
      >
        <Ellipsis size={16} />
      </button>
    </div>
  )
})

function LibrarySidebar(props: Props) {
  const { folders, workspace, visible, onPanel, navigating } = props
  return (
    <aside
      className="library"
      aria-label={folders.current ? '文件夹导航' : '知识库导航'}
      style={visible ? undefined : { display: 'none' }}
    >
      <BookShelf
        hasUpdate={props.hasUpdate}
        documentId={props.home || folders.current ? null : props.activeId}
        folders={folders}
        books={workspace.books}
        current={workspace.baseId}
        onHome={props.onHome}
        onPanel={onPanel}
        visible={visible}
        onCreate={props.onCreateBook}
        onImport={props.onImportLakebook}
        onRename={props.onRenameBook}
        onExport={props.onExportBook}
        onDelete={props.onDeleteBook}
        inert={navigating ? '' : undefined}
      />
      {folders.current ? (
        <FolderTree
          key={folders.current.id}
          root={folders.current}
          folders={folders}
          visible={visible}
        />
      ) : (
        <DocumentTree {...props} />
      )}
    </aside>
  )
}

function DocumentTree(props: Props) {
  const { workspace, activeId, activeTitle, navigating, visible, onOpen, onCreateDoc } = props
  const { baseId, books } = workspace
  const currentBook = books.find((book) => book.id === baseId)
  const { menu, popup, closeMenu, toggleMenu, handleKey } = useLibraryMenu<Doc>(
    visible && !navigating,
  )
  const tree = props.directory
  const { rows, isOpen, ready, toggle, loadMore } = tree
  const { viewport, start, end, setScrollTop } = useTreeWindow(tree, rowHeight, visible)
  const range = useCallback((start: number, end: number) => tree.range(start, end), [tree])
  const batch = useBatchSelection({ baseId: baseId ?? undefined }, range, props.folders.onFail)

  function moveSelection(move: Move) {
    if (!batch.checked('d:' + move.id) || !baseId) return props.onMoveDoc(move)
    const parent = move.parentId ?? undefined
    const title = rows.find((row) => 'doc' in row && row.doc.id === parent)
    const label = title && 'doc' in title ? title.doc.title : currentBook?.name
    batch.show('move', { base: baseId, parent }, label)
  }

  const {
    drag,
    start: startDrag,
    over,
    clear,
    end: endDrag,
    drop,
  } = useDrag(tree.branchEnd, closeMenu, moveSelection)
  const inert = navigating ? '' : undefined

  useLayoutEffect(() => {
    const el = viewport.current
    if (!ready || !el) return
    const index = tree.rows.findIndex((row) => 'doc' in row && row.doc.id === activeId)
    const y = Math.max(0, index) * rowHeight
    if (y < el.scrollTop || y + rowHeight > el.scrollTop + el.clientHeight) {
      el.scrollTop = Math.max(0, y - el.clientHeight / 2)
    }
    setScrollTop(el.scrollTop)
    closeMenu()
    // A navigation within this tree should not recenter it.
  }, [tree, ready, closeMenu])

  useLayoutEffect(() => {
    function reveal(event: Event) {
      const { id } = (event as CustomEvent<NoteRef>).detail
      const el = viewport.current
      if (id === undefined || !el) return
      const index = tree.reveal(id)
      if (index < 0) return
      const top = Math.max(0, index * rowHeight - el.clientHeight / 2)
      setScrollTop(top)
      requestAnimationFrame(() => { if (el.isConnected) el.scrollTop = top })
    }
    window.addEventListener('qimo-reveal-note', reveal)
    return () => window.removeEventListener('qimo-reveal-note', reveal)
  }, [tree, viewport])

  const item = menu?.item
  return (
    <section className="tree-pane" aria-busy={navigating || undefined} onKeyDown={(event) => menu ? handleKey(event) : batch.key(event)}>
      <div className="tree-heading" inert={inert}>
        {currentBook && (
          <button
            title="设置知识库图标"
            aria-label="设置知识库图标"
            onClick={() => props.onIcon(currentBook.id)}
          >
            <BookIcon book={currentBook} size={29} />
          </button>
        )}
        <button
          className="book"
          aria-expanded={item === null}
          title="切换或管理知识库"
          onClick={(event) => toggleMenu(event, null)}
        >
          <strong className="label">{currentBook?.name || '选择知识库'}</strong>
          <ChevronsUpDown size={14} />
        </button>
        <button
          className="new-root"
          title="新建文档"
          aria-label="新建文档"
          disabled={baseId === null}
          onClick={() => onCreateDoc(null)}
        >
          <Plus size={17} />
        </button>
      </div>
      <button
        className="library-home"
        aria-current={props.home ? 'page' : undefined}
        aria-label="知识库首页"
        disabled={baseId === null || navigating}
        onClick={() => baseId !== null && props.onHome(baseId)}
      >
        <House size={16} />
        首页
      </button>
      <div className="directory" inert={inert}>
        {!batch.active && <span>目录</span>}
        {baseId !== null && batch.controls}
        {!batch.active && <TreeToggle tree={tree} />}
      </div>
      <div
        ref={viewport}
        className="tree"
        onScroll={(event) => {
          closeMenu()
          setScrollTop(event.currentTarget.scrollTop)
        }}
        onDragEnd={endDrag}
        onDragLeave={(event) => {
          if (event.target === event.currentTarget) clear()
        }}
        onDrop={drop}
      >
        <div style={{ flex: '0 0 ' + start * rowHeight + 'px' }} />
        {rows.slice(start, end).map((row, i) => {
          if ('parent' in row)
            return (
              <button
                key={'more-' + row.parent}
                className="load"
                disabled={row.loading}
                style={{ paddingLeft: Math.min(row.depth, 7) * 15 + 20 }}
                onClick={() => void loadMore(row.parent)}
              >
                {row.loading ? '加载中…' : row.failed ? '重新加载' : '加载更多'}
              </button>
            )
          const { id, title } = row.doc
          const active = id === activeId
          return (
            <TreeRow
              key={id}
              row={row}
              index={start + i}
              title={(active ? activeTitle : title) || '未命名文档'}
              active={active && !props.home}
              expanded={isOpen(id)}
              moving={drag?.source === id}
              selected={item?.id === id}
              checked={batch.checked('d:' + id)}
              choose={batch.choose}
              side={drag?.target?.id === id ? drag.target.side : undefined}
              onOpen={onOpen}
              onMenu={toggleMenu}
              onToggle={toggle}
              onStart={startDrag}
              onOver={over}
            />
          )
        })}
        <div style={{ flex: '0 0 ' + (rows.length - end) * rowHeight + 'px' }} />
        <div
          className={drag?.target?.id === null ? 'tail inside' : 'tail'}
          onDragOver={(event) => over(event, null)}
        >
          {!workspace.docs.length && currentBook && (
            <button onClick={() => onCreateDoc(null)}>
              <Plus size={15} />
              新建文档
            </button>
          )}
        </div>
      </div>
      {menu && (
        <div ref={popup} className={item ? 'popup' : 'popup books'} onClick={closeMenu}>
          {item ? (
            <>
              <button onClick={() => onOpen(item, 'new')}>
                <SquareArrowOutUpRight />在新标签页打开
              </button>
              <button onClick={() => {
                if (batch.checked('d:' + item.id)) batch.show()
                else void batch.choose(item, rows.findIndex((row) => 'doc' in row && row.doc.id === item.id))
              }}>
                <ListChecks />{batch.checked('d:' + item.id) ? '管理选中文档' : '多选'}
              </button>
              <button onClick={() => onCreateDoc(item.id)}>
                <Plus />
                新建子文档
              </button>
              <button onClick={() => manageSelection({ notes: [item], all: false, baseId: item.baseId }, 'copy')}>
                <Copy />复制到…
              </button>
              <button onClick={() => props.onRenameDoc(item)}>
                <PencilLine />
                重命名
              </button>
              <button className="danger" onClick={() => props.onTrashDoc(item)}>
                <Trash2 />
                移入回收站
              </button>
            </>
          ) : (
            <>
              {!!books.length && (
                <div className="book-list">
                  {books.map((book, index) => (
                    <div key={book.id} className="book-row">
                      <button onClick={() => props.onSwitchBook(book.id)}>
                        <BookIcon book={book} size={18} />
                        <span className="label">{book.name}</span>
                        {book.id === baseId && <Check className="checked" />}
                      </button>
                      {books.length > 1 && (
                        <>
                          <button
                            className="order"
                            title="上移"
                            disabled={index === 0}
                            onClick={(event) => {
                              event.stopPropagation()
                              props.onMoveBook(book.id, index - 1)
                            }}
                          >
                            <ArrowUp />
                          </button>
                          <button
                            className="order"
                            title="下移"
                            disabled={index === books.length - 1}
                            onClick={(event) => {
                              event.stopPropagation()
                              props.onMoveBook(book.id, index + 1)
                            }}
                          >
                            <ArrowDown />
                          </button>
                        </>
                      )}
                    </div>
                  ))}
                </div>
              )}
              <button onClick={() => props.onCreateBook()}>
                <Plus />
                新建知识库
              </button>
              {currentBook && (
                <>
                  <button onClick={() => props.onIcon(currentBook.id)}>
                    <ImagePlus />
                    设置知识库图标
                  </button>
                  <button onClick={() => props.onRenameBook(currentBook)}>
                    <PencilLine />
                    重命名知识库
                  </button>
                  <button onClick={() => props.onImportLakebook()}>
                    <FileInput />
                    导入语雀 Lakebook
                  </button>
                  <button onClick={() => props.folders.onImport()}>
                    <FolderInput />
                    导入文件夹
                  </button>
                  <button className="danger" onClick={() => props.onDeleteBook(currentBook)}>
                    <Trash2 />
                    删除知识库
                  </button>
                </>
              )}
            </>
          )}
        </div>
      )}
    </section>
  )
}

export default memo(LibrarySidebar)

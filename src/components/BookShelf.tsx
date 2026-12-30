import React, { memo, useLayoutEffect, useRef, useState } from 'react'
import {
  ChevronDown,
  ChevronsLeft,
  Clock3,
  Ellipsis,
  FileInput,
  Folder,
  FolderInput,
  FolderOpen,
  LibraryBig,
  ListChecks,
  Copy,
  MapPin,
  PencilLine,
  Plus,
  Search,
  Settings,
  Trash2,
  X,
} from 'lucide-react'
import type { FolderNavigation, LocalFolder } from '../folderTypes'
import type { Book, ExportFormat, Panel } from '../types'
import { manageSelection, revealPath } from '../batch'
import { hint, useBindings } from '../shortcuts'
import { ExportMenu } from './BookExport'
import BookIcon from './BookIcon'
import { useLibraryMenu } from './useLibraryMenu'
import './BookShelf.css'

interface Props {
  hasUpdate: boolean
  inert?: ''
  documentId: number | null
  books: Book[]
  current: number | null
  folders: FolderNavigation
  onHome: (id: number) => void
  visible: boolean
  onRename: (book: Book) => void
  onExport: (book: Book, format: ExportFormat) => void
  onDelete: (book: Book) => void
  onImport: () => void
  onCreate: () => void
  onPanel: (name: Panel) => void
}

// A fixed label escapes the scrolling list. Its static position in WebKit
// ignores the scroll offset, so use the visible row's center.
function positionLabel(button: HTMLElement) {
  const { top, height } = button.getBoundingClientRect()
  button.style.setProperty('--label-center', top + height / 2 + 'px')
}

function BookShelf({
  hasUpdate,
  inert,
  visible,
  books,
  documentId,
  current,
  folders,
  onHome,
  onRename,
  onExport,
  onDelete,
  onImport,
  onCreate,
  onPanel,
}: Props) {
  const { menu, popup, closeMenu, toggleMenu, handleKey } = useLibraryMenu<Book | LocalFolder>(
    visible && inert === undefined,
  )
  const target = menu?.item
  const [expanded, setExpanded] = useState(true)
  const [showFolders, setShowFolders] = useState(true)
  const folderList = useRef<HTMLElement>(null)
  const [compact, setCompact] = useState(() => documentId !== null || localStorage.getItem('compactBooks') === 'true')
  // A document temporarily collapses the shelf. Only manual toggles change the preference.
  useLayoutEffect(() => {
    setCompact(documentId !== null || localStorage.getItem('compactBooks') === 'true')
  }, [documentId])
  useBindings()
  const shortcut = hint('search')

  useLayoutEffect(() => {
    if (folders.current) setShowFolders(true)
  }, [folders.current?.id])

  useLayoutEffect(() => {
    if (visible && showFolders) {
      folderList.current?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' })
    }
  }, [folders.current?.id, visible, showFolders])

  function toggleCompact() {
    localStorage.setItem('compactBooks', String(!compact))
    setCompact(!compact)
    setExpanded(true)
    setShowFolders(true)
  }

  function scrollList(event: React.UIEvent<HTMLElement>) {
    closeMenu()
    const button = event.currentTarget.querySelector<HTMLElement>('.choose-book:is(:hover, :focus-visible)')
    if (button) positionLabel(button)
  }

  function renderEntry(item: Book | LocalFolder) {
    const local = 'path' in item
    const selected = item.id === (folders.current?.id ?? current)
    const activeMenu = target?.id === item.id
    return (
      <div
        className="shelf-entry"
        key={item.id}
        data-selected={selected}
        data-menu={activeMenu}
        tabIndex={-1}
        onContextMenu={(event) => toggleMenu(event, item)}
      >
        <button
          className="choose-book"
          aria-current={selected ? 'true' : undefined}
          aria-label={(local ? '打开文件夹 ' : '打开知识库 ') + item.name}
          onPointerEnter={(event) => positionLabel(event.currentTarget)}
          onFocus={(event) => positionLabel(event.currentTarget)}
          onClick={(event) => {
            if (event.ctrlKey) return toggleMenu(event, item)
            closeMenu()
            if (local) folders.onSelect(item)
            else onHome(item.id)
          }}
        >
          {local ? (
            selected ? <FolderOpen size={16} /> : <Folder size={16} />
          ) : (
            <BookIcon book={item} size={22} />
          )}
          <span className="label" title={local ? item.path : item.name}>{item.name}</span>
        </button>
        <button
          className="mini shelf-more"
          title="更多操作"
          aria-label={'更多操作 ' + item.name}
          aria-expanded={activeMenu}
          onClick={(event) => toggleMenu(event, item)}
        >
          <Ellipsis size={16} />
        </button>
      </div>
    )
  }

  return (
    <section
      inert={inert}
      className={'book-shelf' + (compact ? ' compact' : '')}
      aria-label="工作区导航"
      onKeyDown={handleKey}
    >
      <div className="brand">
        <img src="/icon.png" alt="栖墨" width={30} height={30} draggable={false} />
        <strong>栖墨</strong>
        <button
          className="mini compact-toggle"
          title={compact ? '展开知识库栏' : '收起知识库栏'}
          aria-label={compact ? '展开知识库栏' : '收起知识库栏'}
          onClick={toggleCompact}
        >
          <ChevronsLeft size={16} />
        </button>
      </div>
      <nav className="tools" aria-label="查找文档">
        <button
          className="open-search"
          title="搜索全部知识库"
          aria-label="搜索"
          onClick={() => onPanel('search')}
        >
          <Search />
          <span>搜索</span>
          {shortcut && <kbd>{shortcut}</kbd>}
        </button>
        <button title="最近访问" aria-label="最近访问" onClick={() => onPanel('recent')}>
          <Clock3 />
          <span>最近访问</span>
        </button>
      </nav>
      <div className="shelf-heading">
        <button
          className="shelf-disclosure"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          知识库
          <ChevronDown size={13} />
        </button>
        <button
          className="mini"
          aria-label="添加知识库"
          aria-expanded={target === null}
          title="新建或导入知识库"
          onClick={(event) => toggleMenu(event, null)}
        >
          <Plus size={16} />
        </button>
      </div>
      <nav
        className="shelf-books"
        data-expanded={expanded}
        aria-label="知识库列表"
        onScroll={scrollList}
      >
        {books.map(renderEntry)}
      </nav>
      <div className="shelf-heading folder-heading">
        <button
          className="shelf-disclosure"
          aria-expanded={showFolders}
          onClick={() => setShowFolders(!showFolders)}
        >
          文件夹
          <ChevronDown size={13} />
        </button>
        <button
          className="mini"
          aria-label="打开文件夹"
          title="打开本地文件夹"
          onClick={() => {
            setShowFolders(true)
            folders.onPick()
          }}
        >
          <Plus size={16} />
          <FolderOpen size={18} />
        </button>
      </div>
      <nav
        ref={folderList}
        className="shelf-books shelf-folders"
        data-expanded={showFolders}
        aria-label="文件夹列表"
        onScroll={scrollList}
      >
        {folders.roots.map(renderEntry)}
      </nav>
      {menu && (
        <div
          className="popup shelf-menu"
          ref={popup}
          role="group"
          aria-label={
            target ? ('path' in target ? '管理文件夹 ' : '管理知识库 ') + target.name : '添加知识库'
          }
          onClick={closeMenu}
          onContextMenu={(event) => event.preventDefault()}
        >
          {target && 'path' in target ? (
            <>
              <button onClick={() => manageSelection({ folderId: target.id, all: true, notes: [] })}>
                <ListChecks />批量管理
              </button>
              <button onClick={() => revealPath(target.id, '').catch(folders.onFail)}>
                <MapPin />在访达中显示
              </button>
              <button onClick={() => revealPath(target.id, '', true).catch(folders.onFail)}>
                <Copy />复制路径
              </button>
              <button onClick={() => folders.onImport(target)}>
                <LibraryBig />
                转为知识库
              </button>
              <button
                className="danger"
                title="从栖墨移除，保留磁盘上的文件"
                onClick={() => folders.onRemove(target)}
              >
                <X />
                移除
              </button>
            </>
          ) : target ? (
            <>
              <button onClick={() => manageSelection({ baseId: target.id, all: true, notes: [] })}>
                <ListChecks />批量管理
              </button>
              <button onClick={() => onRename(target)}>
                <PencilLine />
                重命名知识库
              </button>
              <ExportMenu key={target.id} onChoose={(format) => onExport(target, format)} />
              <button className="danger" onClick={() => onDelete(target)}>
                <Trash2 />
                删除知识库
              </button>
            </>
          ) : (
            <>
              <button onClick={onCreate}>
                <Plus />
                新建知识库
              </button>
              <button onClick={onImport}>
                <FileInput />
                导入语雀 Lakebook
              </button>
              <button onClick={() => folders.onImport()}>
                <FolderInput />
                导入文件夹
              </button>
            </>
          )}
        </div>
      )}
      <nav className="tools footer" aria-label="其他操作">
        <button title="回收站" aria-label="回收站" onClick={() => onPanel('trash')}>
          <Trash2 />
          <span>回收站</span>
        </button>
        <button
          title={hasUpdate ? '设置 · 有新版本' : '设置'}
          aria-label="打开设置"
          data-update={hasUpdate || undefined}
          onClick={() => onPanel('settings')}
        >
          <Settings />
          <span>设置</span>
        </button>
      </nav>
    </section>
  )
}

export default memo(BookShelf)

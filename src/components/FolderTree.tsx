import React, { memo, useCallback } from 'react'
import {
  Check, ChevronsDownUp, Copy, Ellipsis, FileText, Folder, FolderInput, FolderOpen, FolderPlus,
  ListChecks, MapPin, PencilLine, Plus, RefreshCw, SquareArrowOutUpRight, Trash2,
} from 'lucide-react'
import { manageSelection, newFile, newFolder, revealPath, type BatchAction } from '../batch'
import type { FolderNavigation, LocalFolder } from '../folderTypes'
import { BranchIcon } from './TreeToggle'
import { useBatchSelection } from './useBatchSelection'
import { entryAt, useFolderTree, type Branch } from './useFolderTree'
import { useLibraryMenu } from './useLibraryMenu'
import './FolderTree.css'

interface Props {
  root: LocalFolder
  folders: FolderNavigation
  visible: boolean
}

type Item = { id: string; name: string; directory: boolean; position: number }
const dragType = 'application/x-qimo-file'

interface RowProps {
  name: string
  path: string
  folderId: string
  expanded?: boolean
  active: boolean
  paddingLeft: number
  branch: Branch
  index: number
  position: number
  checked?: boolean
  selected: boolean
  choose: ReturnType<typeof useBatchSelection>['choose']
  toggle: (branch: Branch, name: string, index: number) => void
  open: FolderNavigation['onOpenFile']
  menu: (event: React.MouseEvent<HTMLElement>, item: Item) => void
}

function allowDrop(e: React.DragEvent) {
  if (!e.dataTransfer.types.includes(dragType)) return
  e.preventDefault()
  e.dataTransfer.dropEffect = 'move'
}

const FolderRow = memo(function FolderRow({
  folderId, name, path, expanded, active, paddingLeft, branch, index, position,
  toggle, open, choose, checked, selected, menu,
}: RowProps) {
  const directory = expanded !== undefined
  const item = { id: path, name, directory, position }
  const interactive = !directory && checked !== undefined
  return (
    <div className={['row', active && 'active', selected && 'selected'].filter(Boolean).join(' ')}
      style={{ paddingLeft }} draggable
      data-directory={directory ? path : undefined}
      onDragStart={(event) => {
        event.dataTransfer.effectAllowed = 'move'
        event.dataTransfer.setData(dragType, JSON.stringify(item))
      }}
      onDragOver={directory ? allowDrop : undefined}
      onContextMenu={(event) => menu(event, item)}>
      <button className="folder-open" title={path}
        aria-current={active ? 'page' : undefined}
        aria-expanded={expanded}
        role={interactive ? 'checkbox' : undefined}
        aria-checked={interactive ? checked : undefined}
        onClick={(event) => {
          if (directory) toggle(branch, name, index)
          else if (interactive || event.shiftKey) void choose({ folderId, path, title: name }, position, event.shiftKey)
          else open(path, event.metaKey || event.detail > 1 ? 'new' : 'current')
        }}
        onAuxClick={(event) => {
          if (!directory && !interactive && event.button === 1) {
            event.preventDefault()
            open(path, 'background')
          }
        }}>
        {directory ? (
          <>
            <BranchIcon expanded={expanded} />
            {expanded ? <FolderOpen size={16} /> : <Folder size={16} />}
          </>
        ) : interactive ? (
          <span className="batch-box" aria-hidden="true">{checked && <Check size={11} />}</span>
        ) : <FileText size={16} />}
        <span className="label">{name}</span>
      </button>
      <button className="more" title="更多操作" aria-label={'更多操作 ' + name}
        aria-expanded={selected} onClick={(event) => menu(event, item)}><Ellipsis size={16} /></button>
    </div>
  )
})

export default function FolderTree({ root, folders, visible }: Props) {
  const { tree, viewport, setTop, rows, start, before, after } = useFolderTree(root.id, folders, visible)
  const { menu, popup, toggleMenu, closeMenu, handleKey } = useLibraryMenu<Item>(visible)
  const folderId = root.id
  const batch = useBatchSelection({ folderId }, tree.range, folders.onFail)
  const item = menu?.item
  const checked = (path: string) => batch.checked('f:' + folderId + '/' + path)
  const entry = useCallback((item: Item) => ({ folderId, path: item.id, title: item.name }), [folderId])

  function manage(item: Item, action: BatchAction, directory?: string) {
    if (!item.directory && checked(item.id)) {
      batch.show(action, { directory }, directory || undefined)
      return
    }
    const name = item.directory ? item.name : item.name.replace(/\.md$/i, '')
    manageSelection({ folderId, all: false, notes: [entry(item)] }, action,
      { directory, subtree: item.directory, name: action === 'rename' ? name : undefined }, directory)
  }

  function drop(event: React.DragEvent) {
    const raw = event.dataTransfer.getData(dragType)
    if (!raw) return
    event.preventDefault()
    const destination = (event.target as HTMLElement).closest<HTMLElement>('[data-directory]')
    if (!destination) return
    try {
      const source = JSON.parse(raw) as Item
      manage(source, 'move', destination.dataset.directory || '')
    } catch (error) { folders.onFail(error) }
  }

  return (
    <section className="tree-pane folder-tree" aria-label="本地文件夹" onDrop={drop}
      onKeyDown={(event) => menu ? handleKey(event) : batch.key(event)}>
      <div className="tree-heading" title={root.path} data-directory="" onDragOver={allowDrop}
        onContextMenu={(event) => toggleMenu(event, null)}>
        <FolderOpen size={20} />
        <strong className="label">{root.name}</strong>
        <button className="mini" aria-label="刷新文件夹" title="刷新文件夹" onClick={() => tree.invalidate([])}>
          <RefreshCw size={15} />
        </button>
        <button className="mini" aria-label="新建文件或文件夹" title="新建文件或文件夹" onClick={(event) => toggleMenu(event, null)}>
          <Plus size={17} />
        </button>
      </div>
      <div className="directory">
        {!batch.active && <span>目录</span>}
        {batch.controls}
        {!batch.active && <button className="small-button tree-toggle" title="收起全部" aria-label="收起全部"
          disabled={!tree.expanded()} onClick={tree.collapseAll}>
          <ChevronsDownUp size={16} />
        </button>}
      </div>
      <div className="tree" ref={viewport}
        onScroll={(event) => { closeMenu(); setTop(event.currentTarget.scrollTop) }}
        onContextMenu={(event) => { if (event.target === event.currentTarget) toggleMenu(event, null) }}>
        <div style={{ flex: '0 0 ' + before + 'px' }} />
        {rows.map((row, i) => {
          const { branch, depth, index } = row
          const current = entryAt(row)
          const paddingLeft = Math.min(depth, 7) * 15 + 4
          if (!current) {
            const retry = branch.error
            const key = branch.path + '\0' + index
            if (!retry && branch.total) {
              return <div key={key} className="folder-placeholder" aria-hidden="true" />
            }
            return (
              <button className="load" key={key} style={{ paddingLeft: paddingLeft + 20 }}
                title={retry} disabled={!retry} onClick={() => tree.invalidate([branch.path])}>
                <span className="label">{retry ? '读取失败，点击重试' : branch.total === 0 ? '暂无 Markdown 文件' : '正在加载…'}</span>
              </button>
            )
          }
          return (
            <FolderRow key={current.path} name={current.name} path={current.path} folderId={folderId}
              expanded={current.directory ? branch.children.has(current.name) : undefined}
              active={folders.file === current.path} paddingLeft={paddingLeft}
              branch={branch} index={index} position={start + i} toggle={tree.toggle} open={folders.onOpenFile}
              checked={checked(current.path)} selected={item?.id === current.path}
              choose={batch.choose} menu={toggleMenu} />
          )
        })}
        <div style={{ flex: '0 0 ' + after + 'px' }} />
        {!after && <div className="tail" data-directory="" onDragOver={allowDrop}
          onContextMenu={(event) => toggleMenu(event, null)} />}
      </div>
      {menu && <div ref={popup} className="popup" onClick={closeMenu}>
        {!item || item.directory ? <>
          <button onClick={() => newFile(folderId, item?.id || '')}><Plus />新建 Markdown 文件</button>
          <button onClick={() => newFolder(folderId, item?.id || '')}><FolderPlus />新建文件夹</button>
        </> : <>
          <button onClick={() => folders.onOpenFile(item.id, 'new')}><SquareArrowOutUpRight />在新标签页打开</button>
          <button onClick={() => checked(item.id) ? batch.show() : void batch.choose(entry(item), item.position)}>
            <ListChecks />{checked(item.id) ? '管理选中文档' : '多选'}
          </button>
          <button onClick={() => manage(item, 'copy')}><Copy />复制到…</button>
        </>}
        {item && <>
          <button onClick={() => manage(item, 'rename')}><PencilLine />重命名</button>
          <button onClick={() => manage(item, 'move')}><FolderInput />移动到…</button>
        </>}
        <button onClick={() => revealPath(folderId, item?.id || '').catch(folders.onFail)}><MapPin />在访达中显示</button>
        <button onClick={() => revealPath(folderId, item?.id || '', true).catch(folders.onFail)}><Copy />复制路径</button>
        {item && <button className="danger" onClick={() => manage(item, 'delete')}><Trash2 />移至废纸篓</button>}
      </div>}
    </section>
  )
}

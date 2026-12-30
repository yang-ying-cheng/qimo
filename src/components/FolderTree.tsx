import React, { memo } from 'react'
import { ChevronsDownUp, FileText, Folder, FolderOpen, RefreshCw } from 'lucide-react'
import type { FolderNavigation, LocalFolder } from '../folderTypes'
import { BranchIcon } from './TreeToggle'
import { entryAt, useFolderTree, type Branch } from './useFolderTree'
import './FolderTree.css'

interface Props {
  root: LocalFolder
  folders: FolderNavigation
  visible: boolean
}

interface RowProps {
  name: string
  path: string
  expanded?: boolean
  active: boolean
  paddingLeft: number
  branch: Branch
  index: number
  toggle: (branch: Branch, name: string, index: number) => void
  open: FolderNavigation['onOpenFile']
}

const FolderRow = memo(function FolderRow({
  name,
  path,
  expanded,
  active,
  paddingLeft,
  branch,
  index,
  toggle,
  open,
}: RowProps) {
  const directory = expanded !== undefined
  return (
    <button
      className={active ? 'row active' : 'row'}
      title={path}
      aria-current={active ? 'page' : undefined}
      aria-expanded={expanded}
      style={{ paddingLeft }}
      onClick={() => (directory ? toggle(branch, name, index) : open(path))}
    >
      {directory ? (
        <>
          <BranchIcon expanded={expanded} />
          {expanded ? <FolderOpen size={16} /> : <Folder size={16} />}
        </>
      ) : (
        <FileText size={16} />
      )}
      <span className="label">{name}</span>
    </button>
  )
})

export default function FolderTree({ root, folders, visible }: Props) {
  const { tree, viewport, setTop, rows, before, after } = useFolderTree(root.id, folders, visible)
  return (
    <section className="tree-pane folder-tree" aria-label="本地文件夹">
      <div className="tree-heading" title={root.path}>
        <FolderOpen size={20} />
        <strong className="label">{root.name}</strong>
        <button
          className="mini"
          aria-label="刷新文件夹"
          title="刷新文件夹"
          onClick={() => tree.invalidate([])}
        >
          <RefreshCw size={15} />
        </button>
      </div>
      <div className="directory">
        <span>目录</span>
        <button
          className="small-button tree-toggle"
          title="收起全部"
          aria-label="收起全部"
          disabled={!tree.expanded()}
          onClick={tree.collapseAll}
        >
          <ChevronsDownUp size={16} />
        </button>
      </div>
      <div
        className="tree"
        ref={viewport}
        onScroll={(event) => setTop(event.currentTarget.scrollTop)}
      >
        <div style={{ flex: '0 0 ' + before + 'px' }} />
        {rows.map((row) => {
          const { branch, depth, index } = row
          const entry = entryAt(row)
          const paddingLeft = Math.min(depth, 7) * 15 + 4
          if (!entry) {
            const retry = branch.error
            const key = branch.path + '\0' + index
            if (!retry && branch.total) {
              return <div key={key} className="folder-placeholder" aria-hidden="true" />
            }
            return (
              <button
                className="load"
                key={key}
                style={{ paddingLeft: paddingLeft + 20 }}
                title={retry}
                disabled={!retry}
                onClick={() => tree.invalidate([branch.path])}
              >
                <span className="label">
                  {retry ? '读取失败，点击重试' : branch.total === 0 ? '暂无 Markdown 文件' : '正在加载…'}
                </span>
              </button>
            )
          }

          return (
            <FolderRow
              key={entry.path}
              name={entry.name}
              path={entry.path}
              expanded={entry.directory ? branch.children.has(entry.name) : undefined}
              active={folders.file === entry.path}
              paddingLeft={paddingLeft}
              branch={branch}
              index={index}
              toggle={tree.toggle}
              open={folders.onOpenFile}
            />
          )
        })}
        <div style={{ flex: '0 0 ' + after + 'px' }} />
      </div>
    </section>
  )
}

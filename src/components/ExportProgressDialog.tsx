import React, { useLayoutEffect, useRef } from 'react'
import { CircleAlert, FileOutput, X } from 'lucide-react'
import type { ExportTask } from '../exportTask'
import './TransferDialog.css'
import './BookExport.css'

export default function ExportProgressDialog({ task }: { task: ExportTask }) {
  const { progress, mode, error } = task.useStatus()
  const action = useRef<HTMLButtonElement>(null)
  const confirming = mode === 'confirm'
  const stopping = mode === 'stopping'
  const done = progress.step ?? progress.done
  const total = progress.steps ?? progress.total
  const stage = progress.stage || progress.title || '正在准备…'
  const format = task.format === 'folder' ? '文件夹' : task.format.toUpperCase()

  useLayoutEffect(() => {
    action.current?.focus({ preventScroll: true })
  }, [mode])

  return (
    <div className="scrim">
      <section
        className="confirm transfer-dialog export-dialog export-progress"
        role="dialog"
        aria-modal="true"
        aria-labelledby="export-title"
        aria-describedby={confirming ? 'export-warning' : undefined}
      >
        <header>
          <h3 id="export-title" aria-live="polite">
            {confirming ? <CircleAlert className="error" /> : <FileOutput />}
            {confirming ? '确定停止导出吗？' : stopping ? '正在停止导出…' : '正在导出'}
          </h3>
          {mode === 'running' && (
            <button className="small-button" aria-label="关闭导出" onClick={task.toggleConfirmation}>
              <X />
            </button>
          )}
        </header>
        <div className="export-target">
          <div className="name" title={task.name}>{task.name}</div>
          <span>{format}</span>
        </div>
        <div className="stage">
          <span className="current" title={stage}>{stage}</span>
          {total > 0 && (
            <span>{task.book ? `${done} / ${total}` : `${Math.floor(done * 100 / total)}%`}</span>
          )}
        </div>
        <progress aria-label="导出进度" max={total || 1} value={total ? done : undefined} />
        <div className="counts">
          {task.book && <span>{progress.done} 篇文档</span>}
          <span>{progress.images} 张图片</span>
          <span>{progress.attachments} 个附件</span>
        </div>
        {confirming && (
          <div className="source" id="export-warning">停止后将清理本次导出的临时文件，原笔记不受影响。</div>
        )}
        {error && <div role="alert">无法停止导出，{error}</div>}
        <footer>
          <button
            className="small-button"
            ref={action}
            disabled={stopping}
            onClick={task.toggleConfirmation}
          >
            {confirming ? '继续导出' : stopping ? '正在停止…' : '取消导出'}
          </button>
          {confirming && (
            <button className="primary destructive" onClick={task.stop}>停止导出</button>
          )}
        </footer>
      </section>
    </div>
  )
}

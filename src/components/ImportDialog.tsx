import { formatSize } from '../formatSize'
import React, { useLayoutEffect, useRef, useState } from 'react'
import { CheckCircle2, CircleAlert, FileInput } from 'lucide-react'
import type { ImportResult, ImportStatus } from '../types'
import './TransferDialog.css'

interface Props {
  status: { useValue: () => ImportStatus }
  busy: boolean
  folder?: boolean
  onClose: () => void
  onRetry: (result: ImportResult) => void
}


export default function ImportDialog({ status: source, busy, folder, onClose, onRetry }: Props) {
  const status = source.useValue()
  const action = useRef<HTMLButtonElement>(null)
  const [warningLimit, setWarningLimit] = useState(50)
  const importing = 'stage' in status
  const failed = 'error' in status
  useLayoutEffect(() => {
    if (!busy) action.current?.focus({ preventScroll: true })
  }, [busy, importing, failed])

  return (
    <div className="scrim">
      <section
        className="confirm transfer-dialog import-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="import-title"
      >
        <h3 id="import-title" aria-live="polite">
          {failed ? (
            <>
              <CircleAlert className="error" />
              导入失败
            </>
          ) : importing ? (
            <>
              <FileInput />
              {folder ? '正在导入文件夹' : '正在导入语雀 Lakebook'}
            </>
          ) : (
            <>
              <CheckCircle2 />
              导入完成
            </>
          )}
        </h3>
        {failed ? (
          <p>{status.error}</p>
        ) : (
          <>
            {status.name && <div className="name">{status.name}</div>}
            {importing && (
              <>
                <div className="stage">
                  {status.stage}
                  {status.total > 0 && (
                    <span>
                      {status.done} / {status.total}
                    </span>
                  )}
                </div>
                <progress
                  aria-label={status.stage}
                  max={status.total || 1}
                  value={status.total ? status.done : undefined}
                />
                <div className="current" title={status.current}>
                  {status.current}
                </div>
              </>
            )}
            <div className="counts">
              <span>{status.documents} 篇文档</span>
              {'groups' in status && <span>{status.groups} 个分组</span>}
              <span>{status.images} 张图片</span>
              <span>{status.attachments} 个附件</span>
              <span>资源共 {formatSize(status.bytes)}</span>
              {status.reused > 0 && <span>已复用 {status.reused} 项本地资源</span>}
            </div>
            {importing ? (
              <div className="source">
                {folder
                  ? '正在将 Markdown 和引用的资源保存到新知识库。网络图片会从原地址下载，源文件保持不变。'
                  : '栖墨会优先复用本地资源，缺少的原图和附件将从语雀下载，不会上传文档正文。'}
              </div>
            ) : (
              <>
                {status.openError && <p>知识库已导入，暂时无法打开。{status.openError}</p>}
                {status.warnings.length > 0 && (
                  <details>
                    <summary>查看 {status.warnings.length} 条导入提示</summary>
                    <ul>
                      {status.warnings.slice(0, warningLimit).map((warning, i) => (
                        <li key={i}>{warning}</li>
                      ))}
                    </ul>
                    {warningLimit < status.warnings.length && (
                      <button
                        className="small-button"
                        onClick={() => setWarningLimit((limit) => limit + 50)}
                      >
                        加载更多
                      </button>
                    )}
                  </details>
                )}
              </>
            )}
          </>
        )}
        {!importing && (
          <footer>
            {!failed && status.openError ? (
              <>
                <button className="small-button" disabled={busy} onClick={() => onClose()}>
                  关闭
                </button>
                <button
                  ref={action}
                  className="primary"
                  disabled={busy}
                  onClick={() => onRetry(status)}
                >
                  {busy ? '正在打开…' : '重新打开'}
                </button>
              </>
            ) : (
              <button ref={action} className="primary" disabled={busy} onClick={() => onClose()}>
                {failed ? '关闭' : '完成'}
              </button>
            )}
          </footer>
        )}
      </section>
    </div>
  )
}

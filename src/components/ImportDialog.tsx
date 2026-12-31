import { formatSize } from '../formatSize'
import React, { useLayoutEffect, useRef, useState } from 'react'
import { CheckCircle2, ChevronLeft, ChevronRight, CircleAlert, FileInput } from 'lucide-react'
import type { ImportResult, ImportStatus } from '../types'
import './TransferDialog.css'

interface Props {
  status: { useValue: () => ImportStatus }
  busy: boolean
  folder?: boolean
  onClose: () => void
  onRetry: (result: ImportResult) => void
}

const pageSize = 20

function SkippedEntries({ entries }: { entries: ImportResult['skipped'] }) {
  const [page, setPage] = useState(0)
  const pages = Math.ceil(entries.length / pageSize)
  const start = page * pageSize
  return (
    <section className="import-skipped" aria-label="未导入的条目">
      <header>
        <strong>未导入的条目</strong>
        {pages > 1 && (
          <div>
            <button className="small-button" aria-label="上一页" disabled={!page} onClick={() => setPage(page - 1)}>
              <ChevronLeft />
            </button>
            <span aria-live="polite">{page + 1} / {pages}</span>
            <button className="small-button" aria-label="下一页" disabled={page + 1 === pages} onClick={() => setPage(page + 1)}>
              <ChevronRight />
            </button>
          </div>
        )}
      </header>
      <ul key={page} tabIndex={0}>
        {entries.slice(start, start + pageSize).map(({ title, reason, unsupported }, i) => (
          <li key={i}>
            <div>{title}</div>
            <span>{unsupported ? '已跳过' : '导入失败'} · {reason}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}

export default function ImportDialog({ status: source, busy, folder, onClose, onRetry }: Props) {
  const status = source.useValue()
  const action = useRef<HTMLButtonElement>(null)
  const [warningLimit, setWarningLimit] = useState(50)
  const importing = 'stage' in status
  const failed = 'error' in status
  const result = !failed && !importing ? status : undefined
  const skipped = result?.skipped?.length ?? 0
  const unsupported = result?.skipped?.reduce((n, entry) => n + Number(entry.unsupported), 0) ?? 0
  const missing = [
    result?.missingImages && `${result.missingImages} 张图片`,
    result?.missingAttachments && `${result.missingAttachments} 个附件`,
  ].filter(Boolean).join('、')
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
          ) : skipped || missing ? (
            <>
              <CircleAlert className="partial" />
              {result?.baseId == null ? '没有可导入的文档' : '导入完成'}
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
            {result && (
              <div className="import-summary" role="status">
                <strong>成功 {result.documents} 篇文档</strong>
                <span>失败 {skipped - unsupported} 篇</span>
                {unsupported > 0 && <span>跳过 {unsupported} 项</span>}
              </div>
            )}
            {(importing || result?.baseId != null) && (
              <div className="counts">
                {importing && <span>{status.documents} 篇文档</span>}
                {'groups' in status && <span>{status.groups} 个分组</span>}
                <span>{status.images} 张图片</span>
                <span>{status.attachments} 个附件</span>
                <span>资源共 {formatSize(status.bytes)}</span>
                {status.reused > 0 && <span>已复用 {status.reused} 项本地资源</span>}
              </div>
            )}
            {importing ? (
              <div className="source">
                {folder
                  ? '正在将 Markdown 和引用的资源保存到新知识库。网络图片会从原地址下载，源文件保持不变。'
                  : '栖墨会优先复用本地资源，按原地址下载公网图片和语雀附件，不会上传文档正文。'}
              </div>
            ) : (
              <>
                {status.openError && <p>知识库已导入，暂时无法打开。{status.openError}</p>}
                {status.baseId == null && <div className="source">未创建新知识库，原有内容保持不变。</div>}
                {missing && <div className="source">{missing}未能导入，相关文档的正文已保留。</div>}
                {skipped > 0 && <SkippedEntries entries={status.skipped} />}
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

import React, { useLayoutEffect, useRef } from 'react'
import { ArrowUpRight, CircleAlert, RefreshCw, X } from 'lucide-react'
import { formatSize } from '../formatSize'
import type { Updates } from '../updates'
import './TransferDialog.css'
import './update.css'

interface Props {
  updates: Updates
}

const dialogTitles: Partial<Record<Updates['phase'], string>> = {
  available: '发现新版本',
  downloading: '正在下载更新',
  saving: '正在保存当前修改…',
  installing: '正在安装更新…',
  failed: '更新失败',
}

export function UpdateSettings({ updates }: Props) {
  const { phase, version, release, automatic, error } = updates
  const checking = phase === 'checking'

  return (
    <section className="update-settings" aria-labelledby="about-title">
      <h3 id="about-title">关于栖墨</h3>
      <div className="update-version">
        <img src="/icon.png" alt="" width={42} height={42} draggable={false} />
        <div>
          <strong>当前版本 {version}</strong>
          <div role="status">
            {phase === 'current' && '已是最新版本'}
            {phase === 'idle' && release && `发现新版本 ${release.version}`}
          </div>
        </div>
        <button disabled={updates.busy || checking} onClick={updates.onCheck}>
          <RefreshCw size={15} aria-hidden="true" />
          {checking ? '正在检查…' : '检查更新'}
        </button>
      </div>
      {phase === 'unavailable' && <div role="alert">{error}</div>}
      <label title="每天最多自动检查一次，有新版本时提醒你">
        <input
          type="checkbox"
          checked={automatic}
          onChange={(event) => updates.onAutomatic(event.currentTarget.checked)}
        />
        启动时自动检查更新
      </label>
      <div className="update-links">
        <button onClick={() => updates.onLink('')}>
          GitHub 项目主页 <ArrowUpRight size={14} aria-hidden="true" />
        </button>
        <button onClick={() => updates.onLink('/releases')}>
          查看更新日志 <ArrowUpRight size={14} aria-hidden="true" />
        </button>
      </div>
    </section>
  )
}

function DownloadProgress({ useProgress }: Pick<Updates, 'useProgress'>) {
  const { received, total, speed } = useProgress()
  const length = total && total > 0 ? total : undefined
  return (
    <>
      <div className="stage">
        <span className="current">
          {formatSize(received)}{length && ` / ${formatSize(length)}`}
        </span>
        {length && <span>{Math.min(100, Math.floor(received * 100 / length))}%</span>}
      </div>
      <progress aria-label="下载进度" max={length} value={length ? received : undefined} />
      <div className="current">{speed > 0 && `${formatSize(speed)}/s`}</div>
    </>
  )
}

export function UpdateDialog({ updates }: Props) {
  const { phase, release, error, onDismiss, onInstall } = updates
  const downloading = phase === 'downloading'
  const confirming = downloading && updates.confirmCancel
  const failed = phase === 'failed'
  const locked = phase === 'saving' || phase === 'installing'
  const action = useRef<HTMLButtonElement>(null)
  const dialog = useRef<HTMLElement>(null)
  const title = confirming ? '确定停止更新吗？' : dialogTitles[phase]

  useLayoutEffect(() => {
    const target = action.current ?? dialog.current
    target?.focus({ preventScroll: true })
  }, [phase, confirming])

  if (!title) return null
  return (
    <div className="scrim">
      <section
        className="confirm transfer-dialog update-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="update-title"
        ref={dialog}
        tabIndex={-1}
      >
        <header>
          <h3 id="update-title" aria-live="polite">
            {failed || confirming ? (
              <CircleAlert className="error" aria-hidden="true" />
            ) : (
              <img src="/icon.png" alt="" width={30} height={30} draggable={false} />
            )}
            {title}
          </h3>
          {!locked && !confirming && (
            <button className="small-button" aria-label="关闭更新" onClick={onDismiss}>
              <X />
            </button>
          )}
        </header>
        {release && (
          <div className="name">
            栖墨 {updates.version} → {release.version}
            {phase === 'available' && !!release.size && ` · ${formatSize(release.size)}`}
          </div>
        )}
        {phase === 'available' && (
          <>
            {release?.notes && (
              <div className="update-notes" role="region" aria-label="更新内容" tabIndex={0}>
                {release.notes}
              </div>
            )}
            <div className="source">安装前会保存当前修改，更新完成后自动重启栖墨。</div>
          </>
        )}
        {downloading && <DownloadProgress useProgress={updates.useProgress} />}
        {locked && (
          <div className="source">请保持栖墨运行，更新完成后会自动重启。</div>
        )}
        {failed && <div role="alert">{error}</div>}
        {!locked && (
          <footer>
            <button className="small-button" ref={action} onClick={onDismiss}>
              {confirming ? '继续下载' : downloading ? '取消更新' : failed ? '关闭' : '稍后更新'}
            </button>
            {confirming && (
              <button className="primary destructive" onClick={updates.onCancel}>停止更新</button>
            )}
            {release && !downloading && (
              <button className="primary" onClick={onInstall}>{failed ? '重试' : '立即更新'}</button>
            )}
          </footer>
        )}
      </section>
    </div>
  )
}

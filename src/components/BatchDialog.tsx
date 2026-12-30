import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ArrowLeft, ChevronRight, FileText, Folder, X } from 'lucide-react'
import {
  batchRequest, listTargets, runBatch,
  type BatchAction, type BatchOptions, type BatchRequest, type BatchResult, type BatchSelection,
  type BatchTarget,
} from '../batch'
import type { ExportProgress } from '../types'
import './BatchDialog.css'

interface Props {
  flush: () => Promise<void>
  onChanged: (result: BatchResult) => void | Promise<void>
}

const labels: Record<BatchAction, string> = {
  move: '移动', copy: '复制', rename: '重命名', replace: '替换', check: '检查失效链接',
  export: '导出', delete: '删除', newFile: '新建 Markdown 文件', newFolder: '新建文件夹',
}
const actions: BatchAction[] = ['move', 'copy', 'rename', 'replace', 'export', 'check', 'delete']
const pageSize = 60

type Fields = {
  options: BatchOptions
  change: (patch: BatchOptions) => void
}

function Destination({ group, options, change, destination }: Fields & { group: BatchSelection; destination?: string }) {
  const [offset, setOffset] = useState(0)
  const [label, setLabel] = useState(destination || (group.folderId ? '根目录' : '选择知识库'))
  const [trail, setTrail] = useState<Array<BatchOptions & { label: string; offset: number }>>([])
  const [targets, setTargets] = useState<BatchTarget[]>()
  const [error, setError] = useState('')
  const { directory, base, parent } = options
  const folder = !!group.folderId
  useEffect(() => {
    let active = true
    setError('')
    setTargets(undefined)
    listTargets(group, { directory, base, parent }, offset, pageSize + 1)
      .then((next) => { if (active) setTargets(next) })
      .catch((err) => { if (active) setError(String(err)) })
    return () => { active = false }
  }, [group, directory, base, parent, offset])

  function enter(item: BatchTarget) {
    setTrail([...trail, { label, offset, base, parent, directory }])
    setLabel(label === '选择知识库' || label === '根目录' ? item.title : label + ' / ' + item.title)
    setOffset(0)
    change(folder ? { directory: item.path } : base ? { parent: item.id } : { base: item.id, parent: undefined })
  }

  function back() {
    const previous = trail.at(-1)
    setTrail(trail.slice(0, -1))
    setLabel(previous?.label || (folder ? '根目录' : '选择知识库'))
    setOffset(previous?.offset || 0)
    change({ base: previous?.base, parent: previous?.parent, directory: previous?.directory })
  }

  return (
    <div className="batch-target">
      <div>
        <button type="button" className="small-button" title="返回上一级" aria-label="返回上一级"
          disabled={!trail.length && !base && !directory} onClick={back}><ArrowLeft size={15} /></button>
        <span title={label}>{folder || base ? '目标位置　' : ''}{label}</span>
        {(!!offset || (targets?.length || 0) > pageSize) && <>
          <button type="button" className="small-button" disabled={!offset} onClick={() => setOffset(offset - pageSize)}>上一页</button>
          <button type="button" className="small-button" disabled={(targets?.length || 0) <= pageSize} onClick={() => setOffset(offset + pageSize)}>下一页</button>
        </>}
      </div>
      <section key={offset + label} aria-label="选择目标位置">
        {targets?.slice(0, pageSize).map((item) => (
          <button key={item.id ?? item.path} className="small-button" type="button" title={item.title} onClick={() => enter(item)}>
            {base ? <FileText size={15} /> : <Folder size={15} />}
            <span>{item.title}</span><ChevronRight size={14} />
          </button>
        ))}
        {error ? <p role="alert">{error}</p> : !targets ? <p>读取中…</p> : !targets.length && <p>已选中当前位置</p>}
      </section>
    </div>
  )
}

function FindFields({ options, change, rename, local }: Fields & { rename: boolean; local: boolean }) {
  return <>
    <div className="batch-fields">
      <label>查找<input required={!rename} placeholder={rename ? '可选' : '输入查找内容'} value={options.find ?? ''}
        onChange={(e) => change({ find: e.target.value })} /></label>
      <label>替换为<input placeholder="留空即删除匹配内容" value={options.replacement ?? ''}
        onChange={(e) => change({ replacement: e.target.value })} /></label>
    </div>
    <div className="batch-checks">
      <label><input type="checkbox" checked={!!options.sensitive} onChange={(e) => change({ sensitive: e.target.checked })} />区分大小写</label>
      <label><input type="checkbox" checked={!!options.regex} onChange={(e) => change({ regex: e.target.checked })} />正则表达式</label>
      {!rename && <>
        <label><input type="checkbox" checked={!!options.code} onChange={(e) => change({ code: e.target.checked })} />包含代码</label>
        {!local && <label><input type="checkbox" checked={!!options.titles} onChange={(e) => change({ titles: e.target.checked })} />包含标题</label>}
      </>}
    </div>
    {options.regex && <p>可使用 $1、$2 引用捕获组。</p>}
  </>
}

function RenameFields({ options, change }: Fields) {
  return (
    <div className="batch-fields">
      <label>前缀<input value={options.prefix ?? ''} onChange={(e) => change({ prefix: e.target.value })} /></label>
      <label>后缀<input value={options.suffix ?? ''} onChange={(e) => change({ suffix: e.target.value })} /></label>
      <label>编号<select value={options.number ?? 0} onChange={(e) => change({ number: Number(e.target.value) })}>
        <option value={0}>不编号</option>
        {[1, 2, 3, 4, 5, 6].map((width) => <option key={width} value={width}>{'1'.padStart(width, '0')}</option>)}
      </select></label>
      <label>起始编号<input type="number" min="0" max="999999999" disabled={!options.number}
        value={options.start ?? 1} onChange={(e) => change({ start: Number(e.target.value) })} /></label>
    </div>
  )
}

function BatchForm({ request, flush, onChanged, group, switchGroup }: Props & {
  request: BatchRequest; group: BatchSelection; switchGroup: (index: number) => void
}) {
  const [action, setAction] = useState<BatchAction>(request.action ?? 'move')
  const [options, setOptions] = useState<BatchOptions>({ start: 1, format: 'folder', ...request.options })
  const [progress, setProgress] = useState<ExportProgress>()
  const [preview, setPreview] = useState<BatchResult>()
  const [finished, setFinished] = useState<BatchResult>()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [stopping, setStopping] = useState(false)
  const task = useRef(0)
  const form = useRef<HTMLFormElement>(null)
  const creating = action === 'newFile' || action === 'newFolder'
  const single = !group.all && group.notes.length === 1
  const file = !!group.folderId
  const moving = action === 'move' || action === 'copy'
  const rename = action === 'rename'
  const dest = action === request.action ? request.destination : undefined
  const count = group.all ? '全部文档' + (group.notes.length ? '，已排除 ' + group.notes.length + ' 篇' : '') : '已选 ' + group.notes.length + ' 项'
  const close = () => batchRequest.set(undefined)

  useLayoutEffect(() => {
    const prior = document.activeElement
    const target = form.current?.querySelector<HTMLInputElement>('input:not([type="checkbox"])')
    if (target) { target.focus(); target.select() }
    else form.current?.focus()
    return () => { if (prior instanceof HTMLElement && prior.isConnected) prior.focus({ preventScroll: true }) }
  }, [])

  function change(patch: BatchOptions) {
    setError('')
    setPreview(undefined)
    setOptions({ ...options, ...patch })
  }

  async function cancel() {
    setStopping(true)
    try {
      await invoke('batch_cancel')
      if (action === 'export') await invoke('cancel_export', { taskId: task.current })
    } catch (e) { setError(String(e)) }
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault()
    if (busy) return
    if (finished || preview && action === 'check') return close()
    setError('')
    setBusy(true)
    setStopping(false)
    setProgress(undefined)
    task.current = ((Date.now() >>> 0) | 0x40000000) >>> 0
    try {
      await flush()
      const result = await runBatch(group, action, options, setProgress, task.current >>> 0, preview?.token)
      if (!creating && !preview) {
        setPreview(result)
        return
      }
      setFinished(result)
      if (action !== 'export') {
        await onChanged(result)
        if (!result.warning && (single || creating) && request.groups.length === 1) close()
      }
    } catch (e) {
      setError(String(e))
      setPreview(undefined)
    } finally {
      setBusy(false)
      setProgress(undefined)
    }
  }

  const fields = { options, change }
  const confirm = creating ? '创建' : preview ? action === 'check' ? '完成' : '确认' + labels[action] : action === 'check' ? '开始检查' : '预览'
  const locked = busy || !!finished
  const heading = creating ? labels[action] : options.subtree ? labels[action] + '文件夹' : '批量管理'
  return (
    <div className="scrim batch-scrim" onClick={(e) => { if (e.target === e.currentTarget && !busy) close() }}>
      <form className="confirm batch-dialog" role="dialog" aria-modal="true" aria-label={heading} tabIndex={-1} ref={form}
        onSubmit={submit} onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault()
            e.stopPropagation()
            if (!busy) close()
          }
          if (e.key === 'Tab') {
            const items = form.current?.querySelectorAll<HTMLElement>('button:enabled, input:enabled, select:enabled')
            if (!items?.length) return
            const first = items[0]
            const last = items[items.length - 1]
            if (e.target === (e.shiftKey ? first : last)) {
              e.preventDefault()
              const target = e.shiftKey ? last : first
              target.focus()
            }
          }
        }}>
        <header>
          <h3>{heading}</h3>
          {!creating && <span>{count}</span>}
          <button className="small-button" type="button" disabled={busy} onClick={close} aria-label="关闭"><X size={17} /></button>
        </header>
        {request.groups.length > 1 && <>
          <p>不同来源分别执行，请选择本次操作范围。</p>
          <select aria-label="操作范围" disabled={busy} value={request.groups.indexOf(group)} onChange={(e) => switchGroup(Number(e.target.value))}>
            {request.groups.map((source, index) => <option key={index} value={index}>{source.label} · {source.notes.length} 篇</option>)}
          </select>
        </>}
        {!finished && <fieldset disabled={locked}>
          {!creating && !options.subtree && (
            <nav aria-label="批量操作">
              {actions.map((value) => (
                <button key={value} className="small-button" aria-pressed={action === value} type="button" onClick={() => {
                  setAction(value)
                  setOptions({ start: 1, format: 'folder', ...(value === request.action ? request.options : undefined) })
                  setPreview(undefined)
                  setError('')
                }}>{labels[value]}</button>
              ))}
            </nav>
          )}
          {moving && <Destination key={action} group={group} {...fields} destination={dest} />}
          {(creating || rename && single) && <label>名称
            <input required placeholder={action === 'newFile' ? '文件名，自动添加 .md' : '输入新名称'}
              value={options.name ?? ''} onChange={(e) => change({ name: e.target.value })} />
          </label>}
          {creating && <p>保存位置　{options.directory || '根目录'}</p>}
          {rename && !single && <RenameFields {...fields} />}
          {(rename && !single || action === 'replace') && <FindFields {...fields} rename={rename} local={file} />}
          {action === 'replace' && <p>{file ? '仅替换 Markdown 正文，保留图片和链接地址，直接保存到原文件。' : '替换内容保存为草稿，已发布的正文保持不变。'}</p>}
          {action === 'check' && <p>检查文档链接和本地图片，跳过网络资源。</p>}
          {action === 'delete' && <p>{file ? '选中项目将移至系统废纸篓。' : '文档及其子文档将移入回收站，可从回收站恢复。'}</p>}
          {file && (rename || action === 'move') &&
            <label className="batch-checks"><input type="checkbox" checked={!!options.incoming} onChange={(e) => change({ incoming: e.target.checked })} />
              同步更新其他 Markdown 文件中的引用（扫描整个文件夹）</label>}
          {!file && moving && <p>同时处理子文档，重复选择的分支只执行一次。</p>}
          {action === 'export' && <label>导出格式<select value={options.format} onChange={(e) => change({ format: e.target.value as BatchOptions['format'] })}>
            <option value="folder">Markdown 文件夹</option><option value="zip">Markdown 压缩包（ZIP）</option><option value="pdf">PDF（每篇一份）</option>
          </select></label>}
        </fieldset>}
        <div aria-live="polite">
          {busy && <div className="batch-progress">
            <progress value={progress?.total ? progress.done : undefined} max={progress?.total || 1} />
            <p>{stopping ? '正在取消并还原变更…' : progress ? progress.done + ' / ' + progress.total + '　' + progress.title : '正在准备…'}</p>
          </div>}
          {preview && !busy && !finished && <>
            <p>{action === 'check' ? '发现失效链接或图片 ' + preview.changed + ' 处' : '预计处理 ' + preview.changed + ' 项'}
              {preview.changed > preview.examples.length && '，仅展示前 ' + preview.examples.length + ' 项'}</p>
            {preview.warning && <p>{preview.warning}</p>}
            {preview.examples.length > 0 && <ol>{preview.examples.map((item, i) => <li key={i}>{item}</li>)}</ol>}
          </>}
          {finished && <p>已{labels[action]} {finished.changed} 项。{finished.warning || finished.exported}</p>}
          {error && <p role="alert">{error}</p>}
        </div>
        <footer>
          {finished?.exported && <button className="small-button" type="button" onClick={() => invoke('reveal_export').catch((err) => setError(String(err)))}>在访达中显示</button>}
          {!finished && <button className="small-button" type="button" disabled={stopping && busy} onClick={busy ? cancel : close}>取消</button>}
          {!busy && <button className={'primary' + (action === 'delete' && preview && !finished ? ' destructive' : '')}
            disabled={!finished && (moving && !file && !options.base || !!preview && action !== 'check' && !preview.changed)} type="submit">
            {finished ? '完成' : confirm}
          </button>}
        </footer>
      </form>
    </div>
  )
}

export default function BatchDialog(props: Props) {
  const request = batchRequest.useValue()
  const [index, setIndex] = useState(0)
  useEffect(() => { if (!request) setIndex(0) }, [request])
  if (!request) return null
  return <BatchForm {...props} request={request} group={request.groups[index] || request.groups[0]} key={index} switchGroup={setIndex} />
}

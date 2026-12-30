import React, { memo, useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  type LucideIcon,
  AlignCenter,
  AlignJustify,
  AlignLeft,
  AlignRight,
  ArrowDownToLine,
  ArrowUpToLine,
  BookPlus,
  Bold,
  CaseSensitive,
  Check,
  Clipboard,
  ClipboardPaste,
  Clock3,
  Code,
  CodeXml,
  Columns2,
  Copy,
  Download,
  Eraser,
  FilePlus2,
  Heading1,
  Heading2,
  Heading3,
  Heading4,
  Heading5,
  Heading6,
  Highlighter,
  History,
  Image,
  IndentDecrease,
  IndentIncrease,
  Italic,
  Keyboard,
  Link,
  List,
  ListChecks,
  ListOrdered,
  ListTree,
  LockKeyhole,
  Merge,
  MessageSquareText,
  Minus,
  PaintBucket,
  PaintRoller,
  PanelLeft,
  PencilLine,
  Pilcrow,
  PlusSquare,
  Quote,
  Redo2,
  RemoveFormatting,
  RotateCcw,
  Save,
  Scissors,
  Search,
  Settings2,
  Sigma,
  SquareDashed,
  Strikethrough,
  Subscript,
  Superscript,
  Table,
  TextCursorInput,
  Trash2,
  Underline,
  Undo2,
  X,
} from 'lucide-react'
import {
  chord,
  conflict,
  hint,
  keyParts,
  recording,
  saveBindings,
  setRecording,
  shortcuts,
  syncMenu,
  useBindings,
  type Shortcut,
} from '../shortcuts'
import './ShortcutSettings.css'

const icons: Record<string, LucideIcon> = {
  search: Search,
  'new-document': FilePlus2,
  'new-book': BookPlus,
  save: Save,
  'edit-document': PencilLine,
  publish: Save,
  sidebar: PanelLeft,
  outline: ListTree,
  reading: PencilLine,
  recent: Clock3,
  trash: Trash2,
  backup: Download,
  restore: History,
  settings: Settings2,
  shortcuts: Keyboard,
  formatPainter: PaintRoller,
  clearFormat: RemoveFormatting,
  h1: Heading1,
  h2: Heading2,
  h3: Heading3,
  h4: Heading4,
  h5: Heading5,
  h6: Heading6,
  paragraph: Pilcrow,
  bold: Bold,
  italic: Italic,
  strikethrough: Strikethrough,
  underline: Underline,
  color: CaseSensitive,
  bgColor: Highlighter,
  sup: Superscript,
  sub: Subscript,
  alignmentLeft: AlignLeft,
  alignmentCenter: AlignCenter,
  alignmentRight: AlignRight,
  alignmentJustify: AlignJustify,
  indent: IndentIncrease,
  outdent: IndentDecrease,
  slash: PlusSquare,
  orderedList: ListOrdered,
  unorderedList: List,
  taskList: ListChecks,
  quote: Quote,
  code: Code,
  codeblock: CodeXml,
  link: Link,
  hr: Minus,
  math: Sigma,
  image: Image,
  table: Table,
  cellBgColor: PaintBucket,
  mergeCell: Merge,
  verticalAlignTop: ArrowUpToLine,
  verticalAlignMiddle: Columns2,
  verticalAlignBottom: ArrowDownToLine,
  toggleBorder: SquareDashed,
  openSearchPanel: Search,
  undo: Undo2,
  redo: Redo2,
  selectAll: TextCursorInput,
  cut: Scissors,
  copy: Copy,
  paste: Clipboard,
  plainPaste: ClipboardPaste,
}
const groups = [...new Set(shortcuts.map((item) => item.group))]

interface RowProps {
  item: Shortcut
  binding: string
  active: boolean
  pending: boolean
  onCancel: () => void
  onRecord: (item: Shortcut) => void
  onUpdate: (item: Shortcut, key: string) => void
}

const ShortcutRow = memo(function ShortcutRow({
  item,
  binding,
  active,
  pending,
  onCancel,
  onRecord,
  onUpdate,
}: RowProps) {
  const Icon = icons[item.id] || (item.group === '插入' ? MessageSquareText : CaseSensitive)
  const changed = binding !== item.key
  return (
    <div className={active ? 'grid row capturing' : 'grid row'} data-command={item.id}>
      <div className="name">
        <Icon size={16} />
        {item.label}
        {changed && <i title="已修改" />}
      </div>
      <div className="binding">
        <button
          className={'shortcut' + (!binding ? ' empty' : '') + (active ? ' active' : '')}
          aria-label={(item.fixed ? '系统' : '修改') + item.label + '快捷键'}
          disabled={item.fixed || pending}
          title={item.fixed ? '系统快捷键' : active ? '点击取消' : '点击后按下新组合键'}
          onClick={() => (active ? onCancel() : onRecord(item))}
        >
          {active
            ? '请按组合键…'
            : binding
              ? keyParts(binding).map((part) => <kbd key={part}>{part}</kbd>)
              : '添加快捷键'}
          {item.fixed && <LockKeyhole size={12} />}
        </button>
        {!item.fixed && (
          <div className="row-actions">
            {active ? (
              <button aria-label="取消录制" title="取消录制" onClick={onCancel}>
                <X size={15} />
              </button>
            ) : (
              <>
                {binding && (
                  <button
                    aria-label={'清除' + item.label + '快捷键'}
                    title="清除快捷键"
                    onClick={() => onUpdate(item, '')}
                  >
                    <Eraser size={14} />
                  </button>
                )}
                {changed && (
                  <button
                    aria-label={'恢复' + item.label + '默认快捷键'}
                    title="恢复默认快捷键"
                    onClick={() => onUpdate(item, item.key)}
                  >
                    <RotateCcw size={14} />
                  </button>
                )}
              </>
            )}
          </div>
        )}
      </div>
      <div className="markdown">
        {item.markdown?.split(' ').map((part) => (
          <kbd key={part}>{part}</kbd>
        ))}
      </div>
    </div>
  )
})

export default function ShortcutSettings({ onFail }: { onFail: (error: unknown) => void }) {
  const bindings = useBindings()
  const list = useRef<HTMLDivElement>(null)
  const [filter, setFilter] = useState('全部')
  const [query, setQuery] = useState('')
  const [current, setCurrent] = useState<Shortcut>()
  const [pending, setPending] = useState(false)
  const [confirmReset, setConfirmReset] = useState(false)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')
  const changed = shortcuts.filter((item) => bindings[item.id] !== item.key).length
  const visible = useMemo(() => {
    const keyword = query.toLowerCase().replaceAll(/\s/g, '')
    return groups
      .filter((group) => filter === '全部' || group === filter)
      .map((group) => ({
        group,
        items: shortcuts.filter((item) => {
          if (item.group !== group) return false
          if (!keyword) return true
          const key = bindings[item.id].replace(/Key|Digit/g, '')
          return [item.label, hint(item.id), key, item.markdown].some((text) =>
            text?.toLowerCase().replaceAll(/\s/g, '').includes(keyword),
          )
        }),
      }))
      .filter((section) => section.items.length)
  }, [bindings, filter, query])

  const cancel = useCallback(() => {
    setConfirmReset(false)
    setError('')
    setMessage('')
    setCurrent(undefined)
    if (!recording) return
    setRecording(null)
    void syncMenu().catch(onFail)
  }, [onFail])

  useLayoutEffect(() => {
    window.addEventListener('blur', cancel)
    return () => {
      window.removeEventListener('blur', cancel)
      cancel()
    }
  }, [cancel])

  useLayoutEffect(() => {
    cancel()
    if (list.current) list.current.scrollTop = 0
  }, [filter, query, cancel])

  const update = useCallback(
    async (item?: Shortcut, key = '') => {
      if (pending) return
      const reason = item ? conflict(item, key) : ''
      setError(reason)
      if (reason) return
      setPending(true)
      setCurrent(undefined)
      setRecording(null)
      setConfirmReset(false)
      try {
        await saveBindings(item, key)
        setMessage(item ? '已更新「' + item.label + '」' : '已恢复全部默认快捷键')
      } catch (error) {
        setError('快捷键保存失败，请重试')
        onFail(error)
        await syncMenu().catch(onFail)
      } finally {
        setPending(false)
      }
    },
    [onFail, pending],
  )

  const record = useCallback(
    (item: Shortcut) => {
      if (pending) return
      setError('')
      setMessage('')
      setConfirmReset(false)
      setCurrent(item)
      function capture(event: KeyboardEvent) {
        if (event.key === 'Escape' || event.key === 'Tab') return cancel()
        if (['Shift', 'Meta', 'Control', 'Alt', 'CapsLock'].includes(event.key)) return
        if (event.key === 'Backspace' || event.key === 'Delete') return void update(item, '')
        const key = chord(event, item.id === 'edit-document')
        if (!key) {
          setError('请按住 ⌘ 或 ⌃，再按字母、数字、回车或常用标点')
          return
        }
        void update(item, key)
      }
      setRecording(capture)
      void syncMenu({}).catch((reason) => {
        if (recording === capture) cancel()
        onFail(reason)
      })
    },
    [cancel, onFail, pending, update],
  )

  return (
    <div
      className="shortcuts"
      onClick={(event) => {
        if (event.target === event.currentTarget) cancel()
      }}
    >
      <div className="filters">
        <nav aria-label="快捷键分类">
          {['全部', ...groups].map((group) => (
            <button key={group} aria-pressed={filter === group} onClick={() => setFilter(group)}>
              {group}
            </button>
          ))}
        </nav>
        <label>
          <Search size={15} />
          <input
            value={query}
            aria-label="搜索快捷键"
            placeholder="搜索功能、按键或语法"
            onFocus={cancel}
            onInput={(event) => setQuery(event.currentTarget.value)}
          />
          {query && (
            <button aria-label="清空搜索" onClick={() => setQuery('')}>
              <X size={14} />
            </button>
          )}
        </label>
      </div>
      <div className="list" ref={list}>
        {visible.map(({ group, items }) => (
          <section key={group}>
            <div className="grid heading">
              <strong>{group}</strong>
              <span>快捷键</span>
              <span>Markdown</span>
            </div>
            {items.map((item) => (
              <ShortcutRow
                key={item.id}
                item={item}
                binding={bindings[item.id]}
                active={current === item}
                pending={pending}
                onCancel={cancel}
                onRecord={record}
                onUpdate={update}
              />
            ))}
          </section>
        ))}
        {!visible.length && <p>没有匹配的快捷键</p>}
      </div>
      <footer>
        {confirmReset ? (
          <>
            <span>恢复全部默认快捷键？已修改的 {changed} 项将被重置。</span>
            <button onClick={cancel}>取消</button>
            <button className="confirm" onClick={() => update()}>
              确认恢复
            </button>
          </>
        ) : (
          <>
            <span role="status" className={error ? 'error' : undefined}>
              {error ||
                (current ? (
                  current.id === 'edit-document'
                    ? '按下字母或组合键保存，Esc 取消，Delete 清除'
                    : '按下组合键保存，Esc 取消，Delete 清除'
                ) : message ? (
                  <>
                    <Check size={15} />
                    {message}
                  </>
                ) : (
                  '点击快捷键即可修改，带锁的按键由系统管理'
                ))}
            </span>
            {current ? (
              <button onClick={cancel}>取消录制</button>
            ) : (
              <button disabled={!changed || pending} onClick={() => setConfirmReset(true)}>
                <RotateCcw size={14} />
                恢复全部默认
              </button>
            )}
          </>
        )}
      </footer>
    </div>
  )
}

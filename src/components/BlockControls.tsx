import React, { memo, useLayoutEffect, useRef, useState } from 'react'
import {
  ChevronRight,
  Copy,
  GripVertical,
  IndentIncrease,
  Plus,
  RefreshCw,
  Scissors,
  Trash2,
} from 'lucide-react'
import BlockSubmenu from './BlockSubmenu'
import { insertImage } from '../lakeShortcuts'
import { applyBlockAction, type BlockAction } from '../lakeBlocks'
import { useBlockHandle, type BlockHost } from './useBlockHandle'
import './BlockControls.css'

const groups = [
  { id: 'convert', label: '转化为', icon: RefreshCw, children: true },
  { id: 'delete', label: '删除', icon: Trash2, separator: true },
  { id: 'copy', label: '复制', icon: Copy },
  { id: 'cut', label: '剪切', icon: Scissors },
  { id: 'indent', label: '缩进', icon: IndentIncrease, children: true, separator: true },
  { id: 'insert', label: '在下方添加', icon: Plus, children: true, separator: true },
] as const
const panels = {
  convert: { width: 214, height: 172 },
  indent: { width: 182, height: 90 },
  insert: { width: 280, height: 458 },
}
type Group = (typeof groups)[number]
type Submenu = { id: keyof typeof panels; top: number }

function fit(top: number, height: number) {
  return Math.max(8, Math.min(top, window.innerHeight - height - 8))
}

function menuPosition({ left, top }: { left: number; top: number }) {
  const below = top + 28
  const height = 263
  const y = below + height + 8 <= window.innerHeight ? below : top - height - 4
  return { left: Math.max(8, left + 22 - 182), top: fit(y, height) }
}

function subPosition(left: number, { id, top }: Submenu) {
  const { width, height } = panels[id]
  const x = left + 190 + width <= window.innerWidth - 8 ? left + 190 : left - width - 8
  return { left: Math.max(8, x), top: fit(top + 18 - height / 2, height), width }
}

function BlockControls(props: BlockHost & { onFail: (message: string) => void }) {
  const { editor } = props
  const {
    controls,
    preview,
    anchor,
    setOverGrip,
    opened,
    setOpened,
    dragging,
    drop,
    begin,
    drag,
    finish,
    reset,
  } = useBlockHandle(props)
  const [submenu, setSubmenu] = useState<Submenu>()
  const main = useRef<HTMLDivElement>(null)
  const sub = useRef<HTMLDivElement>(null)
  const focusMenu = useRef<'main' | 'sub'>()
  const hoverTimer = useRef(0)

  function run(action: BlockAction) {
    if (!anchor || props.root.closest('[inert]')) return
    const { id, element } = anchor
    reset()
    function apply(command: BlockAction) {
      try {
        applyBlockAction(editor, id, element, command)
        return true
      } catch (error) {
        props.onFail(error instanceof Error ? error.message : String(error))
        return false
      }
    }
    if (action.type === 'insert' && action.format === 'image') {
      // Wait for a selection before creating the paragraph. Cancelling the
      // chooser or switching notes must not insert an empty block.
      insertImage(
        props.root,
        editor,
        () =>
          props.root.contains(element) &&
          element.id === id &&
          apply({ type: 'insert', format: 'p' }),
      )
      return
    }
    apply(action)
  }

  function handleClick(event: React.MouseEvent) {
    if (!anchor || dragging) return
    // A macOS Control-click can dispatch both contextmenu and click.
    const secondary = event.type === 'contextmenu' || event.ctrlKey
    if (opened) {
      if (!secondary) reset()
      return
    }
    setSubmenu(undefined)
    setOpened(true)
    if (!secondary && !event.detail) focusMenu.current = 'main'
  }

  function hoverRow(item: Group, target: HTMLButtonElement) {
    // Allow diagonal movement to the submenu across neighboring rows.
    if (!submenu) return expand(item, target)
    hoverTimer.current = window.setTimeout(() => expand(item, target), 160)
  }

  function cancelHover() {
    window.clearTimeout(hoverTimer.current)
  }

  function expand(item: Group, target: HTMLButtonElement) {
    cancelHover()
    if (target.disabled || !('children' in item)) {
      setSubmenu(undefined)
      return
    }
    setSubmenu({ id: item.id, top: target.getBoundingClientRect().top })
  }

  function choose(item: Group, event: React.MouseEvent<HTMLButtonElement>) {
    if (!('children' in item)) return run({ type: item.id })
    expand(item, event.currentTarget)
    if (!event.detail) focusMenu.current = 'sub'
  }

  useLayoutEffect(() => {
    const destination = focusMenu.current
    if (!destination) return
    focusMenu.current = undefined
    const menu = destination === 'main' ? main : sub
    menu.current?.querySelector<HTMLButtonElement>('button:enabled')?.focus()
  }, [opened, submenu])

  useLayoutEffect(() => {
    if (!anchor) return
    function keyboard(event: KeyboardEvent) {
      if (event.isComposing || event.key === 'Control') return
      if (event.target instanceof Element && event.target.closest('.table-picker')) return
      if (event.key === 'Escape') {
        if (controls.current?.contains(event.target as Node)) {
          editor.execCommand('focus', { preventScroll: true })
        }
        reset()
        return
      }
      if (!opened) {
        if (!controls.current?.contains(event.target as Node)) reset()
        return
      }
      const inSub = sub.current?.contains(event.target as Node)
      const panel = inSub ? sub.current : main.current
      if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        const items = Array.from(
          panel?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:enabled') ?? [],
        )
        const active = items.indexOf(document.activeElement as HTMLButtonElement)
        const next =
          event.key === 'ArrowDown' ? active + 1 : active < 0 ? items.length - 1 : active - 1
        items[(next + items.length) % items.length]?.focus()
      } else if (event.key === 'ArrowRight' && !inSub) {
        main.current?.querySelector<HTMLButtonElement>('button[aria-haspopup]:focus')?.click()
      } else if (event.key === 'ArrowLeft' && inSub) {
        main.current?.querySelector<HTMLButtonElement>('[aria-expanded="true"]')?.focus()
        setSubmenu(undefined)
      } else {
        if (event.key === 'Tab' || !controls.current?.contains(event.target as Node)) reset()
        return
      }
      event.preventDefault()
      event.stopPropagation()
    }

    window.addEventListener('keydown', keyboard, true)
    return () => {
      cancelHover()
      window.removeEventListener('keydown', keyboard, true)
    }
  }, [anchor, opened, editor, controls, reset])

  if (!anchor) return null
  const { highlight } = anchor
  const textBlock = /^(p|h[1-6]|[out]li|quote)$/.test(anchor.format)
  const position = menuPosition(anchor)

  return (
    <div ref={controls} className="block-controls" onMouseDown={(event) => event.preventDefault()}>
      {opened && !anchor.table && (
        <div
          className="block-highlight"
          style={{
            left: highlight.left,
            top: highlight.top,
            width: highlight.width,
            height: highlight.height,
          }}
        />
      )}
      <button
        className={`block-handle${anchor.table ? ' table-grip' : ''}${dragging ? ' dragging' : ''}`}
        aria-label="块操作"
        aria-haspopup="menu"
        aria-expanded={opened}
        style={{ left: anchor.left, top: anchor.top }}
        onPointerEnter={anchor.table ? () => setOverGrip(true) : undefined}
        onPointerLeave={anchor.table ? () => setOverGrip(false) : undefined}
        onPointerDown={begin}
        onPointerMove={drag}
        onPointerUp={(event) => finish(event, run)}
        onPointerCancel={reset}
        onClick={handleClick}
        onContextMenuCapture={(event) => event.preventDefault()}
        onContextMenu={(event) => {
          event.stopPropagation()
          handleClick(event)
        }}
      >
        <GripVertical size={16} />
        <span className="tooltip" role="tooltip">
          可拖拽和点击
        </span>
      </button>
      {dragging && anchor.table && (
        <div
          className="block-table-preview ne-brick-delegation lakex-default-theme ne-typography-classic"
          ref={preview}
          aria-hidden="true"
        />
      )}
      {drop && (
        <div
          className="block-drop"
          style={{
            left: drop.rect.left,
            top: (drop.after ? drop.rect.bottom : drop.rect.top) - 1,
            width: drop.rect.width,
          }}
        />
      )}
      {opened && (
        <div ref={main} role="menu" aria-label="块操作" className="block-menu" style={position}>
          {groups.map((item) => (
            <React.Fragment key={item.id}>
              {'separator' in item && <div className="separator" role="separator" />}
              <button
                role="menuitem"
                aria-haspopup={'children' in item ? 'menu' : undefined}
                aria-expanded={'children' in item ? submenu?.id === item.id : undefined}
                disabled={!textBlock && (item.id === 'convert' || item.id === 'indent')}
                onPointerEnter={(event) => hoverRow(item, event.currentTarget)}
                onPointerLeave={cancelHover}
                onFocus={(event) => expand(item, event.currentTarget)}
                onClick={(event) => choose(item, event)}
              >
                <item.icon size={14} />
                {item.label}
                {'children' in item && <ChevronRight className="tail" size={14} />}
              </button>
            </React.Fragment>
          ))}
        </div>
      )}
      {opened && submenu && (
        <div
          ref={sub}
          className={'block-menu secondary ' + submenu.id}
          role="menu"
          aria-label={groups.find((item) => item.id === submenu.id)?.label}
          style={subPosition(position.left, submenu)}
          onPointerEnter={cancelHover}
        >
          <BlockSubmenu key={submenu.id} kind={submenu.id} format={anchor.format} onChoose={run} />
        </div>
      )}
    </div>
  )
}

export default memo(BlockControls)

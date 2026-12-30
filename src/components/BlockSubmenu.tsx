import React, { useLayoutEffect, useRef, useState } from 'react'
import { ChevronRight, IndentDecrease, IndentIncrease } from 'lucide-react'
import type { BlockAction } from '../lakeBlocks'
import './BlockSubmenu.css'

interface Props {
  kind: 'convert' | 'insert' | 'indent'
  format: string
  onChoose: (action: BlockAction) => void
}

const indents = [
  { id: 'indent', label: '增加缩进', icon: IndentIncrease },
  { id: 'outdent', label: '减少缩进', icon: IndentDecrease },
] as const
const text = [
  ...Array.from({ length: 6 }, (_, i) => ['h' + (i + 1), '标题 ' + (i + 1), 'h' + (i + 1)]),
  ['p', '正文', 'paragraph'],
  ['oli', '有序列表', 'orderedList'],
  ['uli', '无序列表', 'unorderedList'],
  ['tli', '任务列表', 'taskList'],
]
const conversion = [...text, ['codeblock', '代码块', 'codeblock']]
const layout = [
  ['alert', '高亮块'],
  ['quote', '引用'],
  ['columns', '分栏'],
  ['collapse', '折叠块'],
]
const layoutSection = { title: '布局和样式', items: layout, compact: false }
const convertSections = [{ title: '文本', items: conversion, compact: true }, layoutSection]
const insertSections = [
  {
    title: '基础',
    compact: false,
    items: [
      ['image', '图片'],
      ['table', '表格'],
      ['label', '状态'],
      ['hr', '分割线'],
    ],
  },
  layoutSection,
  {
    title: '程序员',
    compact: false,
    items: [
      ['codeblock', '代码块'],
      ['math', '公式'],
    ],
  },
  { title: '文本', items: text, compact: true },
]

const dimensions = Array.from({ length: 8 }, (_, i) => i + 1)

export default function BlockSubmenu({ kind, format, onChoose }: Props) {
  const inserting = kind === 'insert'
  const table = useRef<HTMLButtonElement>(null)
  const picker = useRef<HTMLDivElement>(null)
  const [position, setPosition] = useState<{ left: number; top: number }>()
  const [size, setSize] = useState({ row: 3, col: 3 })
  const focusGrid = useRef(false)

  function hoverItem(id: string, target: HTMLButtonElement) {
    if (id !== 'table') {
      setPosition(undefined)
      return
    }
    const rect = target.getBoundingClientRect()
    const panel = target.closest('.block-menu')!.getBoundingClientRect()
    const x = panel.right + 204 < window.innerWidth ? panel.right + 5 : panel.left - 201
    setPosition({
      left: Math.max(6, x),
      top: Math.max(6, Math.min(rect.top - 8, window.innerHeight - 230)),
    })
  }

  function choose(id: string, target: HTMLButtonElement) {
    if (id === 'table') {
      focusGrid.current = true
      hoverItem(id, target)
      return
    }
    onChoose({ type: inserting ? 'insert' : 'convert', format: id })
  }

  useLayoutEffect(() => {
    if (!focusGrid.current) return
    focusGrid.current = false
    picker.current?.querySelector<HTMLButtonElement>('[tabindex="0"]')?.focus()
  }, [position, size])

  function tableKey(event: React.KeyboardEvent) {
    let { row, col } = size
    if (event.key === 'ArrowLeft' && col > 1) col--
    else if (event.key === 'ArrowRight' && col < 8) col++
    else if (event.key === 'ArrowUp' && row > 1) row--
    else if (event.key === 'ArrowDown' && row < 8) row++
    else if (event.key === 'Escape' || event.key === 'ArrowLeft') {
      table.current?.focus()
      setPosition(undefined)
      return
    } else return
    event.preventDefault()
    focusGrid.current = true
    setSize({ row, col })
  }

  if (kind === 'indent')
    return (
      <>
        {indents.map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            className="indent-item"
            role="menuitem"
            onClick={() => onChoose({ type: id })}
          >
            <Icon size={15} />
            {label}
          </button>
        ))}
      </>
    )

  return (
    <>
      <div className={inserting ? 'inserting' : undefined} onScroll={() => setPosition(undefined)}>
        {(inserting ? insertSections : convertSections).map((section) => (
          <section key={section.title}>
            {inserting && <div className="section-title">{section.title}</div>}
            <div className={section.compact ? 'symbols' : 'tiles'}>
              {section.items.map(([id, label, icon]) => (
                <button
                  key={id}
                  ref={id === 'table' ? table : undefined}
                  role="menuitem"
                  aria-label={label}
                  title={icon ? label : undefined}
                  className={!inserting && format === id ? 'active' : undefined}
                  aria-haspopup={id === 'table' ? 'grid' : undefined}
                  aria-expanded={id === 'table' ? !!position : undefined}
                  onPointerEnter={(event) => hoverItem(id, event.currentTarget)}
                  onFocus={(event) => hoverItem(id, event.currentTarget)}
                  onKeyDown={(event) => {
                    if (event.key === 'ArrowRight' && id === 'table')
                      choose(id, event.currentTarget)
                  }}
                  onClick={(event) => choose(id, event.currentTarget)}
                >
                  {icon ? (
                    <svg aria-hidden="true">
                      <use href={'#icon-editor-' + icon} />
                    </svg>
                  ) : (
                    <>
                      <svg aria-hidden="true" className="tile-icon">
                        <use className="light" href={'#icon-' + label + '-light'} />
                        <use className="dark" href={'#icon-' + label} />
                      </svg>
                      {label}
                      {id === 'table' && <ChevronRight size={14} className="arrow" />}
                    </>
                  )}
                </button>
              ))}
            </div>
          </section>
        ))}
      </div>
      {position && (
        <div
          ref={picker}
          className="table-picker"
          style={position}
          role="grid"
          aria-label="选择表格行列"
          onKeyDown={tableKey}
        >
          {dimensions.map((row) => (
            <div key={row} role="row">
              {dimensions.map((col) => (
                <button
                  key={col}
                  role="gridcell"
                  aria-label={row + ' 行 ' + col + ' 列'}
                  tabIndex={row === size.row && col === size.col ? 0 : -1}
                  className={row <= size.row && col <= size.col ? 'filled' : undefined}
                  onPointerEnter={() => setSize({ row, col })}
                  onClick={() => onChoose({ type: 'insert', format: 'table', size: { row, col } })}
                />
              ))}
            </div>
          ))}
          <div className="caption">
            {size.row} 行 × {size.col} 列
          </div>
        </div>
      )}
    </>
  )
}

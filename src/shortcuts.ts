import { externalStore } from './externalStore'
import { invoke, isTauri } from '@tauri-apps/api/core'

export interface Shortcut {
  id: string
  label: string
  key: string
  group: string
  markdown?: string
  fixed?: boolean
}

function group(
  group: string,
  rows: [string, string, string, string?][],
  fixed = false,
): Shortcut[] {
  return rows.map(([id, label, key, markdown]) => ({ id, label, key, markdown, group, fixed }))
}

const application = group('应用', [
  ['search', '搜索全部知识库', 'Cmd+KeyK'],
  ['new-document', '新建文档', 'Cmd+KeyN'],
  ['new-book', '新建知识库', 'Cmd+Shift+KeyN'],
  ['save', '保存', 'Cmd+KeyS'],
  ['edit-document', '预览时编辑文档', 'KeyE'],
  ['publish', '发布或更新文档', 'Cmd+KeyR'],
  ['sidebar', '切换侧栏', 'Cmd+Shift+KeyL'],
  ['outline', '切换大纲', 'Cmd+Shift+KeyO'],
  ['reading', '切换编辑与阅读', 'Cmd+Shift+KeyE'],
  ['new-tab', '新建标签页', 'Cmd+KeyT'],
  ['close-tab', '关闭标签页', 'Cmd+KeyW'],
  ['restore-tab', '重新打开关闭的标签页', 'Cmd+Shift+KeyT'],
  ['next-tab', '下一个标签页', 'Ctrl+Tab'],
  ['previous-tab', '上一个标签页', 'Ctrl+Shift+Tab'],
  ['focus', '专注模式', 'Cmd+Shift+F11'],
  ['references', '知识网络', 'Cmd+Ctrl+KeyB'],
  ['insert-note', '插入文档链接', 'Cmd+Shift+KeyK'],
  ['recent', '最近访问', ''],
  ['trash', '回收站', ''],
  ['backup', '备份数据', ''],
  ['restore', '从备份恢复', ''],
  ['settings', '设置', 'Cmd+Comma'],
  ['shortcuts', '快捷键设置', 'Cmd+Alt+Slash'],
])

export const shortcuts: Shortcut[] = [
  ...application,
  ...group('格式', [
    ['formatPainter', '格式刷', 'Cmd+Shift+KeyS'],
    ['clearFormat', '清除格式', 'Cmd+Backslash'],
    ...Array.from({ length: 6 }, (_, i): [string, string, string, string] => [
      'h' + (i + 1),
      '标题 ' + (i + 1),
      'Cmd+Alt+Digit' + (i + 1),
      '#'.repeat(i + 1) + ' Space',
    ]),
    ['paragraph', '正文', 'Cmd+Alt+Digit0'],
    ['bold', '粗体', 'Cmd+KeyB', '**x** Space'],
    ['italic', '斜体', 'Cmd+KeyI', '_x_ Space'],
    ['strikethrough', '删除线', 'Cmd+Shift+KeyX', '~~x~~ Space'],
    ['underline', '下划线', 'Cmd+KeyU', '++x++ Space'],
    ['fontsizeIncrease', '增大字号', 'Cmd+Alt+Equal'],
    ['fontsizeDecrease', '减小字号', 'Cmd+Alt+Minus'],
    ['color', '字体颜色', 'Cmd+Alt+KeyC'],
    ['bgColor', '背景颜色', 'Cmd+Alt+Shift+KeyH', '==x== Space'],
    ['sup', '上标', 'Cmd+Shift+Period', '^x^ Space'],
    ['sub', '下标', 'Cmd+Shift+Comma', '~x~ Space'],
    ['alignmentLeft', '左对齐', 'Cmd+Alt+KeyL'],
    ['alignmentCenter', '居中对齐', 'Cmd+Shift+KeyC'],
    ['alignmentRight', '右对齐', 'Cmd+Shift+KeyR'],
    ['alignmentJustify', '两端对齐', 'Cmd+Shift+KeyJ'],
    ['indent', '增加缩进', 'Cmd+BracketRight'],
    ['outdent', '减少缩进', 'Cmd+BracketLeft'],
    ['lineHeightIncrease', '增大行高', 'Cmd+Alt+BracketRight'],
    ['lineHeightDecrease', '减小行高', 'Cmd+Alt+BracketLeft'],
  ]),
  ...group('插入', [
    ['slash', '插入卡片', 'Cmd+Slash', '/'],
    ['orderedList', '有序列表', 'Cmd+Shift+Digit7', '1. Space'],
    ['unorderedList', '无序列表', 'Cmd+Shift+Digit8', '* Space'],
    ['taskList', '任务列表', 'Cmd+Alt+KeyT', '[] Space'],
    ['quote', '引用', 'Cmd+Shift+KeyU', '> Space'],
    ['code', '行内代码', 'Cmd+KeyE', '`x` Space'],
    ['link', '插入链接', 'Cmd+Alt+KeyK', '[]() Space'],
    ['hr', '分割线', 'Cmd+Alt+KeyS', '--- Enter'],
    ['math', '公式', '', '$x$ Space'],
    ['codeblock', '代码块', '', '``` Enter'],
    ['table', '插入表格', '', '|x|y| Enter'],
    ['image', '插入图片', '', '![]() Space'],
    ['info', '信息提示框', '', ':::info Enter'],
    ['success', '成功提示框', '', ':::success Enter'],
    ['warning', '警告提示框', '', ':::warning Enter'],
    ['danger', '危险提示框', '', ':::danger Enter'],
    ['tips', '高亮提示框', '', ':::tips Enter'],
  ]),
  ...group('表格', [
    ['cellBgColor', '单元格背景色', 'Cmd+Alt+KeyB'],
    ['mergeCell', '合并单元格', 'Cmd+Shift+Digit1'],
    ['verticalAlignTop', '顶部对齐', 'Cmd+Alt+Shift+KeyT'],
    ['verticalAlignMiddle', '垂直居中', 'Cmd+Alt+Shift+KeyC'],
    ['verticalAlignBottom', '底部对齐', 'Cmd+Alt+Shift+KeyB'],
    ['toggleBorder', '隐藏边框', 'Cmd+Shift+Backslash'],
  ]),
  ...group('编辑', [['openSearchPanel', '查找和替换', 'Cmd+Shift+KeyF']]),
  ...group(
    '编辑',
    [
      ['undo', '撤销', 'Cmd+KeyZ'],
      ['redo', '重做', 'Cmd+Shift+KeyZ'],
      ['selectAll', '全选', 'Cmd+KeyA'],
      ['cut', '剪切', 'Cmd+KeyX'],
      ['copy', '拷贝', 'Cmd+KeyC'],
      ['paste', '粘贴', 'Cmd+KeyV'],
      ['plainPaste', '纯文本粘贴', 'Cmd+Shift+KeyV'],
    ],
    true,
  ),
]

const keyLabels: Record<string, string> = {
  Tab: 'Tab',
  F11: 'F11',
  Enter: '↩',
  Comma: ',',
  Period: '.',
  Slash: '/',
  Backslash: '\\',
  BracketLeft: '[',
  BracketRight: ']',
  Semicolon: ';',
  Quote: "'",
  Backquote: '`',
  Minus: '-',
  Equal: '=',
}
const modifiers: Record<string, string> = { Cmd: '⌘', Ctrl: '⌃', Alt: '⌥', Shift: '⇧' }
const reserved = new Set([
  'Cmd+KeyQ',
  'Cmd+KeyH',
  'Cmd+KeyM',
  'Cmd+Alt+KeyH',
  'Cmd+Ctrl+KeyF',
  'Cmd+Alt+Shift+KeyV',
  'Cmd+Shift+Slash',
  'Cmd+Backquote',
])
const storageKey = 'shortcuts.v1'
type Bindings = Record<string, string>
const defaults: Bindings = Object.fromEntries(shortcuts.map(({ id, key }) => [id, key]))
const appIds = new Set(application.map(({ id }) => id))

export function keyParts(key: string) {
  if (!key) return []
  const parts = key.split('+')
  const code = parts.pop()!
  return [
    ...parts.reverse().map((part) => modifiers[part]),
    keyLabels[code] ?? code.replace(/^(Key|Digit)/, ''),
  ]
}

export function chord(event: KeyboardEvent, singleLetter = false) {
  if (!event.metaKey && !event.ctrlKey)
    return singleLetter && !event.shiftKey && !event.altKey && /^Key[A-Z]$/.test(event.code)
      ? event.code
      : ''
  return [
    event.metaKey && 'Cmd',
    event.ctrlKey && 'Ctrl',
    event.altKey && 'Alt',
    event.shiftKey && 'Shift',
    event.code,
  ]
    .filter(Boolean)
    .join('+')
}

function invalid(key: string, id: string) {
  if (id === 'edit-document' && /^Key[A-Z]$/.test(key)) return false
  const code = key.split('+').at(-1)!
  return (
    !/^(Cmd\+(Ctrl\+)?|Ctrl\+)(Alt\+)?(Shift\+)?\w+$/.test(key) ||
    (!/^(Key[A-Z]|Digit[0-9])$/.test(code) && !Object.hasOwn(keyLabels, code))
  )
}

function load(): Bindings {
  try {
    const saved = JSON.parse(localStorage.getItem(storageKey) || '{}')
    // Upgrades must not take a combination already assigned by the user.
    const values = { ...defaults }
    const custom = new Set(Object.values(saved))
    for (const item of application) {
      if (!Object.hasOwn(saved, item.id) && custom.has(item.key)) values[item.id] = ''
    }
    const used = new Set(reserved)
    for (const item of shortcuts) {
      const key = !item.fixed && Object.hasOwn(saved, item.id) ? saved[item.id] : values[item.id]
      if (typeof key !== 'string' || (key && (invalid(key, item.id) || used.has(key)))) return defaults
      values[item.id] = key
      if (key) used.add(key)
    }
    return values
  } catch {
    return defaults
  }
}

export const bindings = externalStore(load())
export const useBindings = bindings.useValue
type Recorder = (event: KeyboardEvent) => void
export let recording: Recorder | null = null

export function setRecording(handler: Recorder | null) {
  recording = handler
}

function keyMap(values: Bindings) {
  return new Map(shortcuts.filter((item) => values[item.id]).map((item) => [values[item.id], item]))
}

export let byKey = keyMap(bindings.get())

export function hint(id: string) {
  return keyParts(bindings.get()[id]).join(' ')
}

export function conflict(item: Shortcut, key: string) {
  if (!key) return ''
  if (invalid(key, item.id)) return '请按住 ⌘ 或 ⌃，再按字母、数字、回车或常用标点'
  if (reserved.has(key)) return 'macOS 已保留此组合，请换一组按键'
  const other = byKey.get(key)
  if (other && other !== item) return '已用于「' + other.label + '」，请换一组按键'
  return ''
}

export function appCommand(key: string) {
  const match = byKey.get(key)
  if (match) return appIds.has(match.id) ? match.id : undefined

  // Only the original, unchanged Cmd shortcuts have a legacy Ctrl alias.
  if (!key.startsWith('Ctrl+') || key.includes('Alt+')) return
  const alias = key.replace('Ctrl+', 'Cmd+')
  const fallback = byKey.get(alias)
  if (fallback?.key === alias && appIds.has(fallback.id)) return fallback.id
}

export function syncMenu(values: Bindings = bindings.get()) {
  if (!isTauri()) return Promise.resolve()
  const bindings = Object.fromEntries(
    application
      .filter((item) => item.id !== 'edit-document' && item.id in values)
      .map((item) => [item.id, values[item.id]]),
  )
  return invoke<void>('sync_shortcut_menu', { bindings })
}

export async function saveBindings(item?: Shortcut, key = '') {
  const next = item ? { ...bindings.get(), [item.id]: key } : defaults
  const changes = Object.entries(next).filter(([id, key]) => key !== defaults[id])
  await syncMenu(next)
  if (changes.length) localStorage.setItem(storageKey, JSON.stringify(Object.fromEntries(changes)))
  else localStorage.removeItem(storageKey)
  byKey = keyMap(next)
  bindings.set(next)
}

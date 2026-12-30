import type { Lake } from './lake'

// Lake 1.71 models each top-level render unit (including a table or a card)
// as one child of the document root. Keep ids, never move the rendered DOM.
interface Block {
  nodeName: string
  children: Block[]
  data?: string
  parentNode: Block | null
  previousSibling: Block | null
  nextSibling: Block | null
  isConnected: boolean
}

interface Selection {
  firstRange: { start: object; end: object }
}

interface BlockJob {
  selectNodeContents(node: Block): Selection
  getSelection(): Selection
  newRange(start: object): object
  setSelection(selection: Selection | object[]): void
  createElement(name: string, attrs?: Record<string, unknown>): Block
  createHole(name?: string): Block
  createCardNode(name: string, attrs: Record<string, unknown>): Block
  acceptNode(parent: string, child: string): boolean
  appendChild(parent: Block, node: Block): void
  removeChild(root: Block, node: Block): void
  replaceChild(root: Block, node: Block, oldNode: Block): void
  insertBefore(root: Block, node: Block, before: Block): void
  insertAfter(root: Block, node: Block, after: Block): void
  execCommand(command: string, ...args: unknown[]): unknown
}

interface BlockModel {
  document: { rootNode: Block; getNodeById(id: string): Block | undefined }
  editing: { newJob(): BlockJob; commitJob(job: BlockJob): void }
}

const listCommands: Record<string, string> = {
  oli: 'orderedList',
  uli: 'unorderedList',
  tli: 'taskList',
}

export type BlockAction =
  | { type: 'move'; target: string; after: boolean }
  | { type: 'insert'; format: string; size?: { row: number; col: number } }
  | { type: 'convert'; format: string }
  | { type: 'delete' | 'copy' | 'cut' | 'indent' | 'outdent' }

function placeCursor(job: BlockJob, block: Block) {
  const start = job.selectNodeContents(block).firstRange.start
  job.setSelection([job.newRange(start)])
}

function codeText(block: Block): string {
  if (block.nodeName === '#text') return block.data ?? ''
  if (block.nodeName === 'quote') return block.children.map(codeText).join('\n')
  if (!/^(p|h[1-6]|[uot]li)$/.test(block.nodeName)) {
    throw new Error('含有非文本内容，无法转为代码块')
  }
  return block.children.map(codeText).join('')
}

function wrapBlock(job: BlockJob, block: Block, format: 'alert' | 'columns' | 'collapse') {
  const hole = job.createHole(format === 'alert' ? 'alertHole' : 'containerHole')
  const attrs =
    format === 'alert' ? { type: 'info' } : format === 'collapse' ? { open: 'true' } : {}
  const wrapper = job.createElement(format, attrs)
  job.appendChild(hole, wrapper)

  let content = wrapper
  if (format === 'columns') {
    content = job.createElement('column', { width: 0.5 })
    const right = job.createElement('column', { width: 0.5 })
    job.appendChild(wrapper, content)
    job.appendChild(wrapper, right)
    job.appendChild(right, job.createElement('p'))
  } else if (format === 'collapse') {
    job.appendChild(wrapper, job.createElement('summary'))
  }

  // Lake's insert commands replace the selection. Move the actual nodes instead
  // so the original rich text, inline cards and ids survive the conversion.
  const unwrap = format === 'alert' && block.nodeName === 'quote'
  const nodes = unwrap ? [...block.children] : [block]
  if (!nodes.length || nodes.some((node) => !job.acceptNode(content.nodeName, node.nodeName))) {
    throw new Error('此块包含无法转化的内容')
  }
  const root = block.parentNode!
  job.insertAfter(root, hole, block)
  for (const node of nodes) job.appendChild(content, node)
  if (unwrap) job.removeChild(root, block)
  placeCursor(job, nodes[0])
}

function formatBlock(job: BlockJob, block: Block, format: string) {
  if (format === 'alert' || format === 'columns' || format === 'collapse') {
    return wrapBlock(job, block, format)
  }
  if (format === 'codeblock') {
    const code = codeText(block)
    const hole = job.createHole()
    const card = job.createCardNode('codeblock', {
      cardType: 'block',
      value: { mode: 'plain', code },
    })
    job.appendChild(hole, card)
    job.replaceChild(block.parentNode!, hole, block)
    placeCursor(job, hole)
    return
  }

  job.setSelection(job.selectNodeContents(block))
  // Unwrap a quote first. Numbering a heading otherwise keeps its heading style.
  if (block.nodeName === 'quote') job.execCommand('quote')
  if (format === 'quote') job.execCommand('quote')
  else if (listCommands[format]) {
    if (block.nodeName === 'quote' || /^h[1-6]$/.test(block.nodeName)) job.execCommand('style', 'p')
    job.execCommand(listCommands[format])
  } else job.execCommand('style', format)
}

export function applyBlockAction(
  editor: Lake,
  id: string,
  element: HTMLElement,
  action: BlockAction,
) {
  const { document: doc, editing } = editor.kernel.model as unknown as BlockModel
  const root = doc.rootNode
  const block = doc.getNodeById(id)
  if (!block?.isConnected || block.parentNode !== root) return

  if (action.type === 'copy' || action.type === 'cut') {
    if (!element.isConnected || element.id !== id) return
    const range = document.createRange()
    range.selectNode(element)
    // Lake writes its internal clipboard format alongside HTML and plain text.
    if (!editor.execCommand('copy', range)) throw new Error('复制失败，原内容已保留')
    if (action.type === 'copy') return
  }

  if (action.type === 'convert' && action.format === block.nodeName) return

  const job = editing.newJob()
  let labelId: unknown
  switch (action.type) {
    case 'move': {
      const target = doc.getNodeById(action.target)
      if (!target?.isConnected || target.parentNode !== root || target === block) return
      if ((action.after ? target.nextSibling : target.previousSibling) === block) return
      if (action.after) job.insertAfter(root, block, target)
      else job.insertBefore(root, block, target)
      placeCursor(job, block)
      break
    }
    case 'cut':
    case 'delete': {
      const next = block.nextSibling ?? block.previousSibling
      if (next) {
        job.removeChild(root, block)
        placeCursor(job, next)
      } else {
        // Even an empty document needs an editable paragraph.
        const empty = job.createElement('p')
        job.replaceChild(root, empty, block)
        placeCursor(job, empty)
      }
      break
    }
    case 'insert': {
      const paragraph = job.createElement('p')
      job.insertAfter(root, paragraph, block)
      placeCursor(job, paragraph)
      const { format } = action
      if (format === 'table') {
        const width = element.closest('.ne-engine')?.clientWidth ?? element.clientWidth
        job.execCommand('table', { ...action.size, width, widthMode: 'contain' })
      } else if (format === 'hr') {
        job.execCommand('hr')
      } else if (format === 'math' || format === 'label') {
        const id = job.execCommand('insertCard', format, null, true)
        if (format === 'label') labelId = id
      } else if (format !== 'p') {
        formatBlock(job, paragraph, format)
      }
      break
    }
    case 'convert':
      formatBlock(job, block, action.format)
      break
    case 'indent':
    case 'outdent':
      job.setSelection(job.selectNodeContents(block))
      job.execCommand(action.type)
      break
  }
  // Commands can replace the original block. Collapse the resulting selection
  // so the next keystroke does not replace the entire converted paragraph.
  if (action.type === 'convert' || action.type === 'indent' || action.type === 'outdent') {
    job.setSelection([job.newRange(job.getSelection().firstRange.end)])
  }
  editing.commitJob(job)
  editor.execCommand('focus', { preventScroll: true })
  if (typeof labelId === 'string') editor.renderer?.emitPluginEvent('openLabelEditor', labelId)
}

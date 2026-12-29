<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch, type Component } from 'vue'
import {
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
} from 'lucide-vue-next'
import {
  bindings,
  chord,
  conflict,
  hint,
  keyParts,
  recording,
  saveBindings,
  shortcuts,
  syncMenu,
  type Shortcut,
} from '../shortcuts'

const emit = defineEmits<{ fail: [error: unknown] }>()
const icons: Record<string, Component> = {
  search: Search,
  'new-document': FilePlus2,
  'new-book': BookPlus,
  save: Save,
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
const filter = ref('全部')
const query = ref('')
const list = ref<HTMLElement>()
const current = shallowRef<Shortcut>()
const pending = ref(false)
const confirmReset = ref(false)
const message = ref('')
const error = ref('')
const changed = computed(() => shortcuts.filter((item) => bindings.value[item.id] !== item.key))
const visible = computed(() => {
  const keyword = query.value.toLowerCase().replaceAll(/\s/g, '')
  return groups
    .map((group) => ({
      group,
      items: shortcuts.filter((item) => {
        if (item.group !== group || (filter.value !== '全部' && filter.value !== group))
          return false
        const key = bindings.value[item.id].replace(/Key|Digit/g, '')
        return [item.label, hint(item.id), key, item.markdown].some((text) =>
          text?.toLowerCase().replaceAll(/\s/g, '').includes(keyword),
        )
      }),
    }))
    .filter((section) => section.items.length)
})

watch([filter, query], () => {
  cancel()
  if (list.value) list.value.scrollTop = 0
})

function cancel() {
  confirmReset.value = false
  error.value = ''
  message.value = ''
  if (!current.value) return
  current.value = undefined
  recording.value = null
  void syncMenu().catch((reason) => emit('fail', reason))
}

function record(item: Shortcut) {
  if (pending.value) return
  if (current.value === item) return cancel()
  error.value = ''
  message.value = ''
  confirmReset.value = false
  current.value = item
  recording.value = (event) => {
    if (event.key === 'Escape' || event.key === 'Tab') return cancel()
    if (['Shift', 'Meta', 'Control', 'Alt', 'CapsLock'].includes(event.key)) return
    if (event.key === 'Backspace' || event.key === 'Delete') return void update(item, '')
    const key = chord(event)
    if (!key) {
      error.value = '请按住 ⌘ 或 ⌃，再按字母、数字、回车或常用标点'
      return
    }
    void update(item, key)
  }
  void syncMenu({}).catch((reason) => {
    cancel()
    emit('fail', reason)
  })
}

async function update(item?: Shortcut, key = '') {
  if (pending.value) return
  error.value = item ? conflict(item, key) : ''
  if (error.value) return
  pending.value = true
  current.value = undefined
  recording.value = null
  confirmReset.value = false
  try {
    await saveBindings(item, key)
    message.value = item ? '已更新「' + item.label + '」' : '已恢复全部默认快捷键'
  } catch (reason) {
    error.value = '快捷键保存失败，请重试'
    emit('fail', reason)
    await syncMenu().catch((reason) => emit('fail', reason))
  } finally {
    pending.value = false
  }
}

onMounted(() => window.addEventListener('blur', cancel))
onBeforeUnmount(() => {
  window.removeEventListener('blur', cancel)
  cancel()
})
</script>

<template>
  <div class="shortcuts" @click.self="cancel">
    <div class="filters">
      <nav aria-label="快捷键分类">
        <button
          v-for="group in ['全部', ...groups]"
          :key="group"
          :aria-pressed="filter === group"
          @click="filter = group"
        >
          {{ group }}
        </button>
      </nav>
      <label>
        <Search :size="15" />
        <input
          v-model="query"
          aria-label="搜索快捷键"
          placeholder="搜索功能、按键或语法"
          @focus="cancel"
        />
        <button v-if="query" aria-label="清空搜索" @click="query = ''"><X :size="14" /></button>
      </label>
    </div>
    <div class="list" ref="list">
      <section v-for="{ group, items } in visible" :key="group">
        <div class="grid heading">
          <strong>{{ group }}</strong>
          <span>快捷键</span>
          <span>Markdown</span>
        </div>
        <div
          v-for="item in items"
          :key="item.id"
          class="grid row"
          :data-command="item.id"
          :class="{ capturing: current === item }"
        >
          <div class="name">
            <component
              :is="icons[item.id] || (group === '插入' ? MessageSquareText : CaseSensitive)"
              :size="16"
            />
            {{ item.label }}
            <i v-if="changed.includes(item)" title="已修改" />
          </div>
          <div class="binding">
            <button
              class="shortcut"
              :class="{ empty: !bindings[item.id], active: current === item }"
              :aria-label="(item.fixed ? '系统' : '修改') + item.label + '快捷键'"
              :disabled="item.fixed || pending"
              :title="
                item.fixed ? '系统快捷键' : current === item ? '点击取消' : '点击后按下新组合键'
              "
              @click="record(item)"
            >
              <template v-if="current === item">请按组合键…</template>
              <template v-else-if="bindings[item.id]">
                <kbd v-for="part in keyParts(bindings[item.id])" :key="part">{{ part }}</kbd>
              </template>
              <template v-else>添加快捷键</template>
              <LockKeyhole v-if="item.fixed" :size="12" />
            </button>
            <div v-if="!item.fixed" class="row-actions">
              <button
                v-if="current === item"
                aria-label="取消录制"
                title="取消录制"
                @click="cancel"
              >
                <X :size="15" />
              </button>
              <template v-else>
                <button
                  v-if="bindings[item.id]"
                  :aria-label="'清除' + item.label + '快捷键'"
                  title="清除快捷键"
                  @click="update(item, '')"
                >
                  <Eraser :size="14" />
                </button>
                <button
                  v-if="changed.includes(item)"
                  :aria-label="'恢复' + item.label + '默认快捷键'"
                  title="恢复默认快捷键"
                  @click="update(item, item.key)"
                >
                  <RotateCcw :size="14" />
                </button>
              </template>
            </div>
          </div>
          <div class="markdown">
            <kbd v-for="part in item.markdown?.split(' ')" :key="part">{{ part }}</kbd>
          </div>
        </div>
      </section>
      <p v-if="!visible.length">没有匹配的快捷键</p>
    </div>
    <footer>
      <template v-if="confirmReset">
        <span>恢复全部默认快捷键？已修改的 {{ changed.length }} 项将被重置。</span>
        <button @click="cancel">取消</button>
        <button class="confirm" @click="update()">确认恢复</button>
      </template>
      <template v-else>
        <span role="status" :class="{ error }">
          <template v-if="error">{{ error }}</template>
          <template v-else-if="current">按下组合键保存，Esc 取消，Delete 清除</template>
          <template v-else-if="message"><Check :size="15" />{{ message }}</template>
          <template v-else>点击快捷键即可修改，带锁的按键由系统管理</template>
        </span>
        <button v-if="current" @click="cancel">取消录制</button>
        <button v-else :disabled="!changed.length || pending" @click="confirmReset = true">
          <RotateCcw :size="14" />恢复全部默认
        </button>
      </template>
    </footer>
  </div>
</template>

<style scoped>
.shortcuts {
  min-height: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  font-size: 13px;
}
.filters,
nav,
label,
button,
.binding,
.row-actions,
.name,
.markdown,
footer,
footer span {
  display: flex;
  align-items: center;
  gap: 6px;
}
.filters {
  justify-content: space-between;
  margin-bottom: 14px;
  gap: 14px;
}
nav {
  gap: 2px;
}
button,
input {
  border: none;
  color: inherit;
  font: inherit;
  background: none;
  white-space: nowrap;
}
button {
  cursor: pointer;
  border-radius: 6px;
  padding: 6px 10px;
}
button:enabled:hover {
  background: var(--hover);
}
button:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
button:disabled {
  cursor: default;
}
button[aria-pressed='true'],
button[aria-pressed='true']:hover,
.confirm {
  background: var(--tint);
  color: var(--accent);
  font-weight: 600;
}
svg {
  stroke-width: 1.75;
  flex: none;
}
label {
  width: min(210px, 32%);
  color: var(--muted);
  border: 1px solid var(--line);
  border-radius: 7px;
  padding: 0 8px;
}
label:focus-within {
  border-color: var(--accent);
}
label button {
  padding: 3px;
}
input {
  flex: 1;
  width: 0;
  outline: none;
  color: var(--ink);
  height: 30px;
}
.list {
  flex: 1;
  overflow: auto;
  min-height: 0;
  border: 1px solid var(--line);
  border-radius: 8px;
}
.grid {
  display: grid;
  grid-template-columns: 33% 42% 25%;
  align-items: center;
  padding: 0 15px;
}
.heading {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--panel);
  height: 36px;
  color: var(--muted);
  font-size: 12px;
}
.heading strong {
  color: var(--ink);
  font-weight: 600;
  font-size: 13px;
}
.row {
  min-height: 41px;
  border-top: 1px solid var(--line);
  scroll-margin-top: 38px;
}
.row:hover,
.capturing {
  background: var(--hover);
}
.name {
  gap: 10px;
}
.name svg,
.row-actions,
.markdown,
.empty,
.shortcut svg {
  color: var(--muted);
}
.name i {
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--accent);
}
.binding,
.shortcut,
.markdown {
  gap: 4px;
}
.shortcut {
  padding: 5px 6px;
  margin-left: -6px;
}
.shortcut.active,
.shortcut:enabled:hover {
  background: var(--tint);
  color: var(--accent);
}
.shortcut.empty {
  font-size: 12px;
}
kbd {
  font:
    12px/20px -apple-system,
    sans-serif;
  padding: 0 5px;
  min-width: 10px;
  text-align: center;
  background: var(--panel);
  border: 1px solid var(--line);
  border-radius: 4px;
  box-shadow: 0 1px 0 var(--line);
}
.markdown kbd:first-child {
  font-family: Menlo, monospace;
}
.row-actions {
  gap: 0;
}
.row-actions button {
  padding: 5px;
}
.row:not(:hover, :focus-within, .capturing) .row-actions {
  opacity: 0;
}
footer {
  justify-content: space-between;
  gap: 8px;
  padding-top: 14px;
  color: var(--muted);
  font-size: 12px;
}
footer span {
  flex: 1;
}
footer button {
  border: 1px solid var(--line);
}
footer button:disabled {
  opacity: 0.55;
}
footer span svg {
  color: var(--accent);
}
.error {
  color: #d15138;
}
p {
  text-align: center;
  margin-top: 40px;
  color: var(--muted);
}
</style>

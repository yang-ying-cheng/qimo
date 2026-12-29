<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, shallowRef, watch } from 'vue'
import {
  ArrowDown,
  ArrowUp,
  BookOpen,
  Check,
  ChevronRight,
  ChevronsUpDown,
  Clock3,
  Ellipsis,
  FileText,
  PencilLine,
  Plus,
  Search,
  Settings,
  Trash2,
} from 'lucide-vue-next'
import type { Doc, Move, Panel, Workspace } from '../types'
import { hint } from '../shortcuts'
import { useDocumentTree } from './useDocumentTree'

const props = defineProps<{
  workspace: Workspace
  activeTitle: string
  activeId: number | null
  navigating: boolean
}>()

const emit = defineEmits<{
  open: [doc: Doc]
  switchBook: [id: number]
  createBook: []
  moveBook: [id: number, position: number]
  renameBook: []
  deleteBook: []
  createDoc: [parentId: number | null]
  renameDoc: [doc: Doc]
  trashDoc: [doc: Doc]
  moveDoc: [move: Move]
  panel: [name: Panel]
  fail: [error: unknown]
}>()

const sidebar = ref<HTMLElement>()
const tree = ref<HTMLElement>()
const popup = ref<HTMLElement>()
const menu = ref<{ doc: Doc | null; top: number }>()
const books = computed(() => props.workspace.books)
const baseId = computed(() => props.workspace.baseId)
const currentBook = computed(() => books.value.find((book) => book.id === baseId.value))
const { rows, open, toggle, loadMore, ready, branchEnd } = useDocumentTree(
  () => props.workspace,
  (error) => emit('fail', error),
)
const rowHeight = 32
const height = ref(600)
const scrollTop = ref(0)
const start = computed(() => Math.max(0, Math.floor(scrollTop.value / rowHeight) - 8))
const end = computed(() =>
  Math.min(rows.value.length, Math.ceil((scrollTop.value + height.value) / rowHeight) + 8),
)
const visible = computed(() => rows.value.slice(start.value, end.value))
const sizeObserver = new ResizeObserver((entries) => {
  height.value = entries[0].contentRect.height
})

function onScroll() {
  menu.value = undefined
  scrollTop.value = tree.value?.scrollTop ?? 0
}

watch(
  visible,
  (items) => {
    for (const row of items) {
      if ('parent' in row && !row.gap && !row.loading && !row.failed) void loadMore(row.parent)
    }
  },
  { flush: 'post' },
)

watch(
  ready,
  () => {
    if (!tree.value) return
    const index = rows.value.findIndex((row) => 'doc' in row && row.doc.id === props.activeId)
    const y = Math.max(0, index) * rowHeight
    if (
      y < tree.value.scrollTop ||
      y + rowHeight > tree.value.scrollTop + tree.value.clientHeight
    ) {
      tree.value.scrollTop = Math.max(0, y - tree.value.clientHeight / 2)
    }
    onScroll()
  },
  { flush: 'post' },
)

function label(doc: Doc) {
  // Only visible rows need to subscribe to title edits.
  return (doc.id === props.activeId ? props.activeTitle : reactive(doc).title) || '未命名文档'
}

let trigger: HTMLElement | null = null
async function toggleMenu(event: MouseEvent, doc: Doc | null) {
  if (!sidebar.value || props.navigating) return
  if (menu.value && menu.value.doc?.id === doc?.id) {
    menu.value = undefined
    return
  }
  trigger = event.currentTarget as HTMLElement
  const top = trigger.getBoundingClientRect().bottom - sidebar.value.getBoundingClientRect().top + 4
  menu.value = { doc, top }
  await nextTick()
  if (menu.value && popup.value && sidebar.value) {
    menu.value.top = Math.max(
      6,
      Math.min(top, sidebar.value.clientHeight - popup.value.offsetHeight - 6),
    )
    popup.value.querySelector<HTMLButtonElement>('button:enabled')?.focus({ preventScroll: true })
  }
}

function closeOutside(event: Event) {
  const target = event.target as Node
  if (menu.value && !popup.value?.contains(target) && !trigger?.contains(target))
    menu.value = undefined
}

function escapeMenu() {
  if (!menu.value) return
  menu.value = undefined
  trigger?.focus({ preventScroll: true })
}

onMounted(() => {
  if (tree.value) sizeObserver.observe(tree.value)
  document.addEventListener('pointerdown', closeOutside)
  document.addEventListener('focusin', closeOutside)
})
onUnmounted(() => {
  sizeObserver.disconnect()
  document.removeEventListener('pointerdown', closeOutside)
  document.removeEventListener('focusin', closeOutside)
})

type Target = { id: number | null; parentId: number | null; side: 'before' | 'after' | 'inside' }
const dragging = shallowRef<Doc>()
const target = shallowRef<Target | null>(null)

const dragRange = computed(() => {
  const source = dragging.value
  if (!source) return
  const first = rows.value.findIndex((row) => 'doc' in row && row.doc === source)
  if (first >= 0) return { first, end: branchEnd(first) }
})

function startDrag(event: DragEvent, doc: Doc) {
  if (!event.dataTransfer) return
  menu.value = undefined
  dragging.value = doc
  event.dataTransfer.effectAllowed = 'move'
  event.dataTransfer.setData('application/x-qimo-document', String(doc.id))
}

function dragOver(event: DragEvent, doc: Doc | null, index = -1) {
  const range = dragRange.value
  if (!range || (index >= range.first && index < range.end)) {
    target.value = null
    return
  }
  event.preventDefault()
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  const y = (event.clientY - rect.top) / rect.height
  const side = !doc ? 'inside' : y < 0.25 ? 'before' : y > 0.75 ? 'after' : 'inside'
  target.value = { id: doc?.id ?? null, parentId: doc?.parentId ?? null, side }
}

function endDrag() {
  target.value = null
  dragging.value = undefined
}

function drop() {
  const source = dragging.value?.id
  const destination = target.value
  endDrag()
  if (source === undefined || !destination) return
  const { id, side } = destination
  if (side === 'inside' || id === null) {
    emit('moveDoc', { id: source, parentId: id })
  } else {
    emit('moveDoc', {
      id: source,
      parentId: destination.parentId,
      ...(side === 'before' ? { beforeId: id } : { afterId: id }),
    })
  }
}
</script>

<template>
  <aside ref="sidebar" class="library" aria-label="知识库导航" @keydown.esc="escapeMenu">
    <button
      class="book"
      :aria-expanded="menu?.doc === null"
      title="切换或管理知识库"
      @click="toggleMenu($event, null)"
    >
      <img class="cover" src="/icon.png" width="32" height="32" alt="" draggable="false" />
      <strong class="label">{{ currentBook?.name || '选择知识库' }}</strong>
      <ChevronsUpDown :size="15" />
    </button>

    <nav class="tools" aria-label="查找文档" :inert="navigating">
      <button @click="emit('panel', 'search')">
        <Search />搜索<kbd v-if="hint('search')">{{ hint('search') }}</kbd>
      </button>
      <button @click="emit('panel', 'recent')"><Clock3 />最近访问</button>
    </nav>

    <div class="directory" :inert="navigating">
      <span>目录</span>
      <button
        title="新建文档"
        aria-label="新建文档"
        :disabled="baseId === null"
        @click="emit('createDoc', null)"
      >
        <Plus :size="17" />
      </button>
    </div>
    <div
      ref="tree"
      class="tree"
      @scroll="onScroll"
      @dragend="endDrag"
      @dragleave.self="target = null"
      @drop.prevent="drop"
    >
      <div :style="{ flex: '0 0 ' + start * rowHeight + 'px' }"></div>
      <!-- A document switch only needs to redraw the old and new active rows. -->
      <template
        v-for="(row, i) in visible"
        :key="'doc' in row ? row.doc.id : 'more-' + row.parent"
        v-memo="
          'doc' in row
            ? [
                row,
                row.doc.hasChildren,
                label(row.doc),
                activeId === row.doc.id,
                open.has(row.doc.id),
                dragging?.id === row.doc.id,
                menu?.doc?.id === row.doc.id,
                target?.id === row.doc.id ? target.side : null,
              ]
            : [row, row.depth, row.loading, row.failed]
        "
      >
        <button
          v-if="'parent' in row"
          class="load"
          :disabled="row.loading"
          :style="{ paddingLeft: Math.min(row.depth, 7) * 15 + 20 + 'px' }"
          @click="loadMore(row.parent)"
        >
          {{ row.loading ? '加载中…' : row.failed ? '重新加载' : '加载更多' }}
        </button>
        <div
          v-else
          class="row"
          :class="[
            {
              active: row.doc.id === activeId,
              moving: row.doc.id === dragging?.id,
              selected: menu?.doc?.id === row.doc.id,
            },
            target?.id === row.doc.id ? target.side : '',
          ]"
          :style="{ paddingLeft: Math.min(row.depth, 7) * 15 + 'px' }"
          draggable="true"
          @dragstart="startDrag($event, row.doc)"
          @dragover.stop="dragOver($event, row.doc, start + i)"
          @contextmenu.prevent="toggleMenu($event, row.doc)"
        >
          <button
            v-if="row.doc.hasChildren"
            class="arrow"
            :aria-expanded="open.has(row.doc.id)"
            :aria-label="!open.has(row.doc.id) ? '展开子文档' : '折叠子文档'"
            @click="toggle(row)"
          >
            <ChevronRight :size="14" />
          </button>
          <span v-else class="spacer"></span>
          <button
            class="document"
            :aria-current="row.doc.id === activeId ? 'page' : undefined"
            :title="label(row.doc)"
            @click="emit('open', row.doc)"
          >
            <FileText :size="15" />
            <span class="label">{{ label(row.doc) }}</span>
          </button>
          <button
            class="more"
            :aria-label="'更多操作 ' + label(row.doc)"
            :aria-expanded="menu?.doc?.id === row.doc.id"
            title="更多操作"
            @click="toggleMenu($event, row.doc)"
          >
            <Ellipsis :size="16" />
          </button>
        </div>
      </template>
      <div :style="{ flex: '0 0 ' + (rows.length - end) * rowHeight + 'px' }"></div>
      <div class="tail" :class="{ inside: target?.id === null }" @dragover="dragOver($event, null)">
        <button v-if="!workspace.docs.length && currentBook" @click="emit('createDoc', null)">
          <Plus :size="15" />新建文档
        </button>
      </div>
    </div>

    <nav class="tools footer" aria-label="其他操作" :inert="navigating">
      <button @click="emit('panel', 'trash')"><Trash2 />回收站</button>
      <button @click="emit('panel', 'settings')"><Settings />设置</button>
    </nav>

    <div
      v-if="menu"
      ref="popup"
      class="popup"
      :class="{ books: menu.doc === null }"
      :style="{ top: menu.top + 'px' }"
      @click="menu = undefined"
    >
      <template v-if="menu.doc === null">
        <div v-if="books.length" class="book-list">
          <div v-for="(book, index) in books" :key="book.id" class="book-row">
            <button @click="emit('switchBook', book.id)">
              <BookOpen /><span class="label">{{ book.name }}</span>
              <Check v-if="book.id === baseId" class="checked" />
            </button>
            <button
              v-if="books.length > 1"
              class="order"
              title="上移"
              :disabled="index === 0"
              @click.stop="emit('moveBook', book.id, index - 1)"
            >
              <ArrowUp />
            </button>
            <button
              v-if="books.length > 1"
              class="order"
              title="下移"
              :disabled="index === books.length - 1"
              @click.stop="emit('moveBook', book.id, index + 1)"
            >
              <ArrowDown />
            </button>
          </div>
        </div>
        <button @click="emit('createBook')"><Plus />新建知识库</button>
        <button v-if="currentBook" @click="emit('renameBook')"><PencilLine />重命名知识库</button>
        <button
          v-if="currentBook"
          :disabled="!!workspace.docs.length"
          class="danger"
          :title="workspace.docs.length ? '仅可删除空知识库' : undefined"
          @click="emit('deleteBook')"
        >
          <Trash2 />删除知识库
        </button>
      </template>
      <template v-else>
        <button @click="emit('createDoc', menu.doc.id)"><Plus />新建子文档</button>
        <button @click="emit('renameDoc', menu.doc)"><PencilLine />重命名</button>
        <button class="danger" @click="emit('trashDoc', menu.doc)"><Trash2 />移入回收站</button>
      </template>
    </div>
  </aside>
</template>

<style scoped>
.library {
  position: relative;
  display: flex;
  flex-direction: column;
  box-sizing: border-box;
  flex: 0 0 auto;
  width: min(256px, 100%);
  height: 100%;
  min-height: 0;
  padding: 14px 10px 10px;
  background: var(--panel);
  color: var(--ink);
  border-right: 1px solid var(--line);
  font-size: 14px;
  user-select: none;
  -webkit-user-select: none;
}
button {
  display: flex;
  align-items: center;
  justify-content: flex-start;
  box-sizing: border-box;
  gap: 9px;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  border-radius: 6px;
  cursor: pointer;
  white-space: nowrap;
}
button:hover:enabled,
.row:hover,
.row.selected {
  background: var(--hover);
}
button:disabled {
  cursor: default;
  opacity: 0.45;
}
button:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
svg {
  flex: none;
  stroke-width: 1.75;
}
.label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.book {
  padding: 6px 9px;
  flex: none;
  margin-bottom: 14px;
}
.book strong {
  font-size: 16px;
  font-weight: 600;
  letter-spacing: 0.1px;
}
.book > svg,
.tools kbd {
  margin-left: auto;
  color: var(--muted);
}
.cover {
  flex: none;
}
.tools {
  padding-bottom: 12px;
  border-bottom: 1px solid var(--line);
}
.tools button,
.popup button {
  padding: 0 11px;
  width: 100%;
  height: 35px;
}
.tools svg,
.popup svg {
  width: 16px;
  height: 16px;
}
.tools kbd {
  font: inherit;
  font-size: 12px;
}
.directory {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin: 15px 4px 7px 11px;
  font-size: 12px;
  color: var(--muted);
  font-weight: 500;
}
.directory button,
.more,
.arrow {
  width: 24px;
  height: 24px;
  flex: none;
  justify-content: center;
}
.tree {
  flex: 1;
  overflow: auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.row,
.load {
  flex: 0 0 32px;
}
.row {
  display: flex;
  align-items: center;
  border-radius: 5px;
  padding-right: 4px;
}
.arrow,
.spacer {
  flex: none;
  width: 20px;
}
.arrow[aria-expanded='true'] svg {
  transform: rotate(90deg);
}
.document {
  min-width: 0;
  flex: 1;
  height: 32px;
  gap: 7px;
}
.document:hover:enabled {
  background: transparent;
}
.row:not(.active) svg {
  color: var(--muted);
}
.row.active,
.row.inside,
.tail.inside {
  background: var(--tint);
  color: var(--accent);
}
.row.active {
  font-weight: 500;
}
.more {
  opacity: 0;
}
.row:hover .more,
.row:focus-within .more,
.row.selected .more {
  opacity: 1;
}
.moving {
  opacity: 0.45;
}
.before {
  box-shadow: inset 0 2px var(--accent);
}
.after {
  box-shadow: inset 0 -2px var(--accent);
}
.inside {
  box-shadow: inset 0 0 0 1px var(--accent);
}
.tail {
  flex: 1 0 16px;
  border-radius: 5px;
}
.tail button {
  padding: 7px 10px;
  color: var(--muted);
  width: 100%;
}
.footer {
  border: 0;
  border-top: 1px solid var(--line);
  padding: 9px 0 0;
}
.popup {
  position: absolute;
  right: 11px;
  z-index: 10;
  border: 1px solid var(--line);
  border-radius: 9px;
  padding: 5px;
  width: min(164px, calc(100% - 22px));
  box-sizing: border-box;
  background: var(--paper);
  box-shadow: 0 5px 20px #151a2417;
  font-size: 13px;
  max-height: calc(100% - 12px);
  overflow: auto;
}
.popup.books {
  width: calc(100% - 22px);
}
.popup button {
  height: 32px;
}
.book-list {
  border-bottom: 1px solid var(--line);
  padding-bottom: 5px;
  margin-bottom: 5px;
  max-height: 35vh;
  overflow: auto;
}
.book-row {
  display: flex;
  align-items: center;
}
.book-row button:first-child {
  flex: 1;
  min-width: 0;
}
.book-row .order {
  width: 26px;
  padding: 0;
  justify-content: center;
  color: var(--muted);
}
.load {
  font-size: 12px;
  color: var(--accent);
}
.checked {
  margin-left: auto;
  color: var(--accent);
}
.danger {
  color: #dc4a47;
}
</style>

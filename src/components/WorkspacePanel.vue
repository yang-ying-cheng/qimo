<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, ref, shallowRef, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import {
  ArrowLeft,
  ChevronRight,
  Keyboard,
  Download,
  FileText,
  History,
  Monitor,
  Moon,
  Search,
  Sun,
  X,
} from 'lucide-vue-next'
import { hint } from '../shortcuts'
import type { ResultDoc, Panel, Theme } from '../types'

const ShortcutSettings = defineAsyncComponent(() => import('./ShortcutSettings.vue'))
const props = defineProps<{ panel: Panel; theme: Theme }>()
const emit = defineEmits<{
  close: []
  switchSettings: [name: 'settings' | 'shortcuts']
  fail: [error: unknown]
  open: [doc: ResultDoc]
  restore: [doc: ResultDoc]
  purge: [doc: ResultDoc]
  setTheme: [theme: Theme]
  backup: []
  recover: []
}>()

const titles = {
  search: '搜索',
  recent: '最近访问',
  trash: '回收站',
  settings: '设置',
  shortcuts: '快捷键',
}
const themes = [
  { value: 'system', title: '跟随系统', icon: Monitor },
  { value: 'light', title: '浅色', icon: Sun },
  { value: 'dark', title: '深色', icon: Moon },
] as const

const input = ref<HTMLInputElement>()
const closeButton = ref<HTMLButtonElement>()
const query = ref('')
const results = shallowRef<ResultDoc[]>([])
const list = ref<HTMLElement>()
const status = ref('')
const composing = ref(false)
const page = ref(0)
const selected = ref(-1)
const pageSize = 30
const term = computed(() => query.value.trim())
const lowerTerm = computed(() => term.value.toLowerCase())
let inFlight: Promise<void> | undefined
const time = new Intl.DateTimeFormat('zh-CN', {
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
})

// App keys each panel separately, so its input and pagination start fresh.
nextTick(() => {
  const focusTarget = input.value ?? closeButton.value
  focusTarget?.focus()
})

watch(term, () => {
  page.value = 0
})
watch(
  [term, page, composing],
  async ([query, current, composingText], _, onCleanup) => {
    const { panel } = props
    if (panel === 'settings' || panel === 'shortcuts') return
    results.value = []
    selected.value = -1
    if (panel === 'search' && (!query || composingText)) {
      status.value = composingText ? '输入中…' : ''
      return
    }
    status.value = panel === 'search' ? '正在搜索…' : '加载中…'
    let active = true
    onCleanup(() => {
      active = false
    })

    // Dispatch immediately when idle. During a read, only the most recent
    // change can survive watcher cleanup and start the next IPC call.
    if (inFlight) await inFlight
    if (!active) return
    const args = { offset: current * pageSize, ...(panel === 'search' ? { query } : {}) }
    inFlight = invoke<ResultDoc[]>(panel + '_documents', args)
      .then((docs) => {
        if (!active) return
        results.value = docs
        if (list.value) list.value.scrollTop = 0
        status.value = current && !docs.length ? '已到最后一页' : ''
      })
      .catch((error) => {
        if (active) status.value = String(error)
      })
      .finally(() => {
        inFlight = undefined
      })
  },
  { immediate: true },
)

function navigate(event: KeyboardEvent) {
  if (composing.value || event.isComposing || event.keyCode === 229 || !results.value.length) return
  if (event.key === 'Enter') emit('open', results.value[Math.max(0, selected.value)])
  else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    const next = selected.value + (event.key === 'ArrowDown' ? 1 : -1)
    selected.value = Math.max(0, Math.min(results.value.length - 1, next))
    list.value?.querySelectorAll('.row')[selected.value]?.scrollIntoView({ block: 'nearest' })
  } else return
  event.preventDefault()
}

// Keep pasted document text inert, including markup and regular expression characters.
function highlight(value: string) {
  const index = lowerTerm.value ? value.toLowerCase().indexOf(lowerTerm.value) : -1
  if (index < 0) return [value]
  const end = index + term.value.length
  return [value.slice(0, index), value.slice(index, end), value.slice(end)]
}
</script>

<template>
  <div class="overlay" @click.self="emit('close')">
    <section
      class="modal"
      :class="{ wide: panel === 'shortcuts' }"
      role="dialog"
      aria-modal="true"
      :aria-label="titles[panel]"
    >
      <header>
        <h2>
          <button
            v-if="panel === 'shortcuts'"
            aria-label="返回设置"
            @click="emit('switchSettings', 'settings')"
          >
            <ArrowLeft :size="18" />
          </button>
          {{ titles[panel] }}
        </h2>
        <button ref="closeButton" aria-label="关闭" @click="emit('close')"><X :size="18" /></button>
      </header>

      <div v-if="panel === 'settings'" class="settings">
        <h3>外观</h3>
        <div class="themes">
          <button
            v-for="item in themes"
            :key="item.value"
            :aria-pressed="theme === item.value"
            @click="emit('setTheme', item.value)"
          >
            <component :is="item.icon" :size="16" />{{ item.title }}
          </button>
        </div>
        <div class="keyboard-entry">
          <button aria-label="快捷键" @click="emit('switchSettings', 'shortcuts')">
            <Keyboard :size="17" /> 快捷键
            <small>{{ hint('shortcuts') }}</small>
            <ChevronRight :size="16" />
          </button>
        </div>
        <h3>本地数据</h3>
        <p>一份备份包含全部知识库、文档、图片和回收站内容。恢复时会替换当前数据。</p>
        <div class="actions">
          <button @click="emit('backup')"><Download :size="15" />备份数据</button>
          <button @click="emit('recover')"><History :size="15" />从备份恢复</button>
        </div>
      </div>

      <ShortcutSettings v-else-if="panel === 'shortcuts'" @fail="emit('fail', $event)" />
      <template v-else>
        <label v-if="panel === 'search'" class="search">
          <Search :size="17" />
          <input
            ref="input"
            v-model="query"
            aria-label="搜索全部知识库"
            placeholder="搜索文档标题和正文"
            @compositionstart="composing = true"
            @compositionend="composing = false"
            @change="composing = false"
            @keydown="navigate"
          />
        </label>
        <div class="list" ref="list">
          <p v-if="!results.length" class="placeholder" role="status">
            <template v-if="status">{{ status }}</template>
            <template v-else-if="panel === 'search'">{{
              term ? '未找到相关文档' : '输入关键词，搜索全部知识库'
            }}</template>
            <template v-else>{{
              panel === 'recent' ? '暂无最近访问的文档' : '回收站为空'
            }}</template>
          </p>
          <div
            v-for="(doc, index) in results"
            :key="doc.id"
            class="row"
            :class="{ highlighted: index === selected }"
          >
            <component
              :is="panel === 'trash' ? 'div' : 'button'"
              class="entry"
              @click="panel !== 'trash' && emit('open', doc)"
            >
              <FileText :size="17" />
              <span class="details">
                <span
                  ><component
                    v-for="(part, i) in highlight(doc.title || '未命名文档')"
                    :key="i"
                    :is="i === 1 ? 'mark' : 'span'"
                    >{{ part }}</component
                  ></span
                >
                <small>{{ doc.path }}</small>
                <small v-if="panel === 'search' && doc.snippet" class="snippet"
                  ><component
                    v-for="(part, i) in highlight(doc.snippet)"
                    :is="i === 1 ? 'mark' : 'span'"
                    :key="i"
                    >{{ part }}</component
                  ></small
                >
              </span>
              <small v-if="panel === 'recent' && doc.lastOpenedAt !== null">{{
                time.format(doc.lastOpenedAt)
              }}</small>
            </component>
            <template v-if="panel === 'trash'">
              <button @click="emit('restore', doc)">恢复</button>
              <button class="danger" @click="emit('purge', doc)">彻底删除</button>
            </template>
          </div>
        </div>
        <footer v-if="page || results.length === pageSize">
          <button :disabled="!page" @click="page--">上一页</button>
          第 {{ page + 1 }} 页
          <button :disabled="results.length < pageSize" @click="page++">下一页</button>
        </footer>
      </template>
    </section>
  </div>
</template>

<style scoped>
.overlay {
  position: fixed;
  inset: 0;
  z-index: 1500;
  display: grid;
  place-items: center;
  background: rgba(16, 22, 32, 0.28);
}
.modal {
  box-sizing: border-box;
  width: min(540px, 94vw);
  max-height: 84vh;
  overflow: auto;
  padding: 20px 22px;
  background: var(--paper);
  color: var(--ink);
  font-size: 14px;
  border: 1px solid var(--line);
  border-radius: 12px;
  box-shadow: 0 12px 42px #0002;
}
h2,
header,
button,
.entry,
.row,
.search,
.actions,
.themes {
  display: flex;
  align-items: center;
  gap: 8px;
}
header {
  justify-content: space-between;
  margin-bottom: 14px;
}
h2,
h3 {
  color: var(--ink);
  font-weight: 600;
  margin: 0;
}
h2 {
  font-size: 17px;
}
h3 {
  font-size: 14px;
  margin-bottom: 10px;
}
button {
  border: 0;
  border-radius: 6px;
  background: transparent;
  font: inherit;
  color: inherit;
  padding: 6px 8px;
  white-space: nowrap;
  cursor: pointer;
}
button:hover {
  background: var(--hover);
}
button:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
svg {
  flex: none;
  stroke-width: 1.75;
}
header button,
.entry svg,
.search,
p,
small {
  color: var(--muted);
}
header button {
  padding: 5px;
}
.modal.wide {
  width: min(760px, 94vw);
  height: min(710px, 84vh);
  overflow: hidden;
  display: flex;
  flex-direction: column;
}
.keyboard-entry button {
  width: 100%;
}
.keyboard-entry small {
  margin-left: auto;
}
.keyboard-entry,
.themes {
  border-bottom: 1px solid var(--line);
  padding-bottom: 20px;
  margin-bottom: 20px;
}
.actions,
.themes {
  flex-wrap: wrap;
}
.settings button {
  border: 1px solid var(--line);
  padding: 9px 13px;
}
.themes button {
  flex: 1;
  justify-content: center;
}
button[aria-pressed='true'] {
  color: var(--accent);
  background: var(--tint);
  border-color: var(--accent);
}
p {
  font-size: 13px;
  line-height: 1.7;
  margin: 0 0 14px;
}
.search {
  padding: 0 12px;
  border: 1px solid var(--line);
  border-radius: 7px;
  margin-bottom: 10px;
}
.search:focus-within {
  border-color: var(--accent);
}
input {
  background: transparent;
  color: var(--ink);
  font: inherit;
  border: 0;
  outline: none;
  flex: 1;
  min-width: 0;
  height: 38px;
}
.list {
  overflow: auto;
  max-height: 54vh;
}
.placeholder {
  margin: 42px 0;
  text-align: center;
}
.entry,
.details {
  flex: 1;
  min-width: 0;
}
.entry {
  text-align: left;
  gap: 10px;
  padding: 10px 8px;
}
.details > * {
  display: block;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.details small {
  margin-top: 4px;
}
small {
  font-size: 12px;
}
.row > button:not(.entry) {
  font-size: 13px;
}
mark {
  background: var(--tint);
  color: var(--accent);
  font-weight: 600;
}
.highlighted .entry {
  background: var(--hover);
}
.details .snippet {
  color: var(--ink);
  white-space: normal;
  overflow-wrap: anywhere;
  font-size: 13px;
}
footer {
  margin-top: 10px;
  border-top: 1px solid var(--line);
  padding-top: 10px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 13px;
  color: var(--muted);
}
button:disabled {
  cursor: default;
  opacity: 0.5;
}
.danger {
  color: #dc4a47;
}
</style>

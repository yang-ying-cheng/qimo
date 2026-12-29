<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import {
  CheckCircle2,
  ChevronRight,
  FilePenLine,
  ListTree,
  PanelLeft,
  Settings2,
  X,
} from 'lucide-vue-next'
import LibrarySidebar from './components/LibrarySidebar.vue'
import WorkspacePanel from './components/WorkspacePanel.vue'
import DocumentStage from './components/DocumentStage.vue'
import ImagePreview from './components/ImagePreview.vue'
import StartPage from './components/StartPage.vue'
import ActionDialog from './components/ActionDialog.vue'
import { useWorkspace } from './useWorkspace'
import { hint } from './shortcuts'
import { useWindow } from './useWindow'

const preview = ref('')
const notice = ref('')
let notifyTimer = 0

function notify(message: unknown) {
  notice.value = message instanceof Error ? message.message : String(message)
  window.clearTimeout(notifyTimer)
  notifyTimer = window.setTimeout(() => {
    notice.value = ''
  }, 5500)
}

const {
  workspace,
  book,
  panel,
  panelVersion,
  question,
  loaded,
  busy,
  progress,
  editor,
  editorGroup,
  active,
  body,
  reading,
  status,
  state,
  navigating,
  ...actions
} = useWorkspace(notify)
const { theme, outline, sidebar } = useWindow(command, actions.close, notify, (message) => {
  if (busy.value) progress.value = message
})

function command(id: string) {
  if (id === 'escape') {
    if (question.value) question.value = undefined
    else if (preview.value) preview.value = ''
    else panel.value = undefined
    return
  }
  if (question.value || preview.value || busy.value) return
  if (panel.value && !['settings', 'shortcuts', 'search'].includes(id)) return
  switch (id) {
    case 'shortcuts':
    case 'settings':
    case 'recent':
    case 'trash':
    case 'search':
      actions.openPanel(id)
      break
    case 'new-document':
      actions.createDoc(null)
      break
    case 'new-book':
      actions.editBook(true)
      break
    case 'save':
      if (active.value)
        void actions
          .flush()
          .then(() => notify('已保存'))
          .catch(notify)
      break
    case 'backup':
      actions.backup()
      break
    case 'restore':
      actions.recover()
      break
    case 'sidebar':
      sidebar.value = !sidebar.value
      break
    case 'outline':
      outline.value = !outline.value
      break
    case 'reading':
      if (active.value) actions.toggleReading()
  }
}

onMounted(actions.start)
onUnmounted(() => window.clearTimeout(notifyTimer))
</script>

<template>
  <div class="workspace" :inert="(busy && !navigating) || !!panel || !!question || !!preview">
    <StartPage v-if="loaded && !book" @create="actions.addBook" @recover="actions.recover" />
    <template v-else>
      <LibrarySidebar
        v-show="sidebar"
        v-if="book"
        :workspace="workspace"
        :active-id="active?.id ?? null"
        :active-title="active?.title ?? ''"
        :navigating="navigating"
        @open="actions.openDocument"
        @switch-book="actions.switchBook"
        @create-book="actions.editBook(true)"
        @rename-book="actions.editBook(false)"
        @delete-book="actions.deleteBook"
        @move-book="actions.moveBook"
        @create-doc="actions.createDoc"
        @rename-doc="actions.renameDoc"
        @trash-doc="actions.removeDoc"
        @move-doc="actions.moveDoc"
        @panel="actions.openPanel"
        @fail="notify"
      />
      <!-- A short navigation keeps the outgoing editor live for the last IME commit.
           Toggling inert on the full subtree forces a layout before IPC can return. -->
      <main class="desk" :inert="busy && (!navigating || !!progress)">
        <header class="topline">
          <button
            class="small-button"
            aria-label="切换侧栏"
            title="切换侧栏"
            @click="sidebar = !sidebar"
          >
            <PanelLeft />
          </button>
          <span class="bar-line"></span>
          <span class="crumb">{{ book?.name || '栖墨' }}</span>
          <template v-if="active">
            <ChevronRight class="crumb-arrow" />
            <span class="crumb current">{{ active.title || '未命名文档' }}</span>
          </template>
          <div class="actions">
            <button
              v-if="active && !reading"
              class="small-button save"
              :class="{ failed: state === 'failed' }"
              :title="('保存 ' + hint('save')).trim()"
              @click="command('save')"
            >
              <CheckCircle2 v-if="state === 'clean'" />{{ status }}
            </button>
            <button
              v-if="active"
              class="small-button"
              :class="{ selected: outline }"
              aria-label="切换大纲"
              title="大纲"
              @click="outline = !outline"
            >
              <ListTree />
            </button>
            <button
              class="small-button"
              title="设置"
              aria-label="打开设置"
              @click="actions.openPanel('settings')"
            >
              <Settings2 />
            </button>
            <button v-if="active" class="primary toggle" @click="command('reading')">
              {{ reading ? '编辑' : '完成' }}
            </button>
          </div>
        </header>
        <DocumentStage
          v-if="active"
          :key="editorGroup + '-' + reading"
          ref="editor"
          :doc-id="active.id"
          :title="active.title"
          :body="body"
          :reading="reading"
          :outline="outline"
          @title="actions.editTitle"
          @changed="actions.changed"
          @fail="notify"
          @preview="preview = $event"
        />
        <div v-else-if="loaded" class="empty">
          <FilePenLine :size="38" />
          <h2>这个知识库还没有文档</h2>
          <button class="primary" @click="actions.createDoc(null)">新建文档</button>
        </div>
        <div v-else-if="!busy" class="empty">
          <p>无法打开本地知识库。请使用栖墨桌面应用。</p>
          <button class="primary" @click="actions.start">重新加载</button>
        </div>
      </main>
    </template>
  </div>
  <WorkspacePanel
    v-if="panel"
    :key="panel + panelVersion"
    :panel="panel"
    :theme="theme"
    :inert="busy || !!question"
    @close="panel = undefined"
    @switch-settings="actions.openPanel($event)"
    @fail="notify"
    @open="actions.openResult"
    @set-theme="theme = $event"
    @restore="actions.restore"
    @purge="(doc) => actions.removeDoc(doc, true)"
    @backup="actions.backup"
    @recover="actions.recover"
  />
  <ImagePreview v-if="preview" :src="preview" @close="preview = ''" />
  <ActionDialog
    v-if="question"
    :label="question.label"
    :text="question.text"
    :name="question.name"
    :danger="question.danger"
    @cancel="question = undefined"
    @confirm="actions.confirmAction"
  />
  <div v-if="notice || progress" class="notice" role="status">
    {{ progress || notice }}
    <button v-if="!progress" class="small-button" aria-label="关闭提示" @click="notice = ''">
      <X />
    </button>
  </div>
</template>

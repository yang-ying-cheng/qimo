<script setup lang="ts">
import { shallowReactive, watch } from 'vue'
import type { Body } from '../types'
import LakePage from './LakePage.vue'

const props = defineProps<{
  docId: number
  title: string
  body: Body
  reading: boolean
  outline: boolean
}>()
const emit = defineEmits<{
  title: [title: string]
  changed: []
  fail: [message: string]
  preview: [src: string]
}>()

type Editor = InstanceType<typeof LakePage>

interface Page {
  editor?: Editor | null
  id: number
  title: string
  body: Body
  used: number
  key: number
}

const pages = shallowReactive<Page[]>([])
let sequence = 0

// Keep layout and the independent Lake histories of at most three documents.
// Reorder by timestamp only. Moving the actual DOM nodes invalidates WebKit's layout.
watch(
  () => [props.docId, props.body, props.title] as const,
  ([id, body, title], previous) => {
    const used = ++sequence
    const page: Page = { id, body, title, key: used, used }
    const index = pages.findIndex((item) => item.id === id)
    if (index >= 0) {
      const cached = pages[index]
      // Local edits already live in Lake. A changed database copy needs a new instance.
      if (previous?.[0] === id || cached.body.content === body.content) page.key = cached.key
      pages[index] = page
    } else if (pages.length < 3) {
      pages.push(page)
    } else {
      const oldest = pages.reduce((a, b) => (a.used < b.used ? a : b))
      if (oldest.editor?.canReplace(body.content)) page.key = oldest.key
      pages[pages.indexOf(oldest)] = page
    }
  },
  { immediate: true },
)

function current() {
  const editor = pages.find((page) => page.id === props.docId)?.editor
  if (!editor) throw new Error('编辑器尚未就绪')
  return editor
}

defineExpose({
  cachedBody: (id: number) => pages.find((page) => page.id === id)?.body,
  focusBody: () => current().focusBody(),
  focusTitle: () => current().focusTitle(),
  snapshot: () => current().snapshot(),
  reusable: () => current().reusable(),
})
</script>

<template>
  <div class="doc-stack">
    <div v-for="page in pages" :key="page.key" class="doc-layer" :inert="page.id !== docId">
      <LakePage
        :ref="(value) => (page.editor = value as Editor | null)"
        :page-id="page.id"
        :front="page.id === docId"
        :title="page.title"
        :content="page.body.content"
        :reading="reading"
        :outline="outline && page.id === docId"
        @title="page.id === docId && emit('title', $event)"
        @changed="page.id === docId && emit('changed')"
        @fail="page.id === docId && emit('fail', $event)"
        @preview="page.id === docId && emit('preview', $event)"
      />
    </div>
  </div>
</template>

<style scoped>
.doc-stack {
  position: relative;
  flex: 1;
  min-height: 0;
}
.doc-layer {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
}
.doc-layer[inert] {
  visibility: hidden;
  pointer-events: none;
  opacity: 0;
}
</style>

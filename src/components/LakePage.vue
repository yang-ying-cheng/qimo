<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { ScanSearch } from 'lucide-vue-next'
import { MAX_CACHED_CHARS, mountLake, readHeadings, type Heading } from '../lake'
import { localImage, type FailedImage } from '../lakeImages'

const props = withDefaults(
  defineProps<{
    pageId?: number
    front?: boolean
    title: string
    content: string
    reading: boolean
    outline: boolean
  }>(),
  { front: true },
)
const emit = defineEmits<{
  title: [title: string]
  changed: []
  fail: [message: string]
  preview: [src: string]
}>()

const toolbar = ref<HTMLElement>()
const root = ref<HTMLElement>()
const scroller = ref<HTMLElement>()
const titleField = ref<HTMLInputElement>()
const selectedImage = ref('')
const headings = shallowRef<Heading[]>([])
const current = ref(0)
const fault = ref('')
const failures = shallowRef<FailedImage[]>([])
const retrying = ref(false)
let mounted: ReturnType<typeof mountLake> | undefined
let scrolled = false
let resetting = false
let edited = false
let frame = 0
let jumpFrame = 0
let outlineTimer = 0

function activeHeading() {
  if (!scroller.value || !mounted || !headings.value.length) return
  const { top, left, width } = scroller.value.getBoundingClientRect()
  const y = top + 75
  // In virtual mode only a handful of blocks have a DOM node. Find the block at the
  // reading position, then binary-search the complete list of model offsets.
  let offset: number | undefined
  if (mounted.virtual) {
    const block = document.elementFromPoint(left + width / 2, y)?.closest('[ne-role="render-unit"]')
    if (block) offset = mounted.instance.kernel.model.document.getNodeById(block.id)?.offset
    if (offset === undefined) return
  }

  let low = 0
  let high = headings.value.length
  while (low < high) {
    const mid = (low + high) >>> 1
    const item = headings.value[mid]
    const above =
      offset === undefined
        ? (headingElement(item.id)?.getBoundingClientRect().top ?? Infinity) <= y
        : item.offset <= offset
    if (above) low = mid + 1
    else high = mid
  }
  current.value = Math.max(0, low - 1)
}

function onScroll() {
  scrolled = !!scroller.value?.scrollTop
  trackScroll()
}

function trackScroll() {
  if (!props.outline || frame || jumpFrame) return
  frame = requestAnimationFrame(() => {
    frame = 0
    activeHeading()
  })
}

function updateOutline() {
  if (!props.outline || !mounted) return
  headings.value = readHeadings(mounted.instance)
  trackScroll()
}

function contentChanged() {
  if (resetting || props.front === false || !root.value?.isConnected) return
  edited = true
  selectedImage.value = ''
  emit('changed')
  if (!props.outline) return
  window.clearTimeout(outlineTimer)
  outlineTimer = window.setTimeout(updateOutline, 300)
}

function cancelJump() {
  cancelAnimationFrame(jumpFrame)
  jumpFrame = 0
}

function headingElement(id: string) {
  return root.value?.querySelector('#' + CSS.escape(id))
}

function jumpTo(heading: Heading, index: number) {
  if (!mounted) return
  cancelJump()
  current.value = index
  const { instance } = mounted
  if (!props.reading) instance.execCommand('headingUnfold', heading.id)
  if (mounted.virtual) instance.renderer?.scrollByNodeId(heading.id)

  // Lake's tiled viewer appends blocks over several frames. Queue only the
  // most recent jump until its element exists and yield to a manual scroll.
  const deadline = performance.now() + 15000
  function reveal() {
    jumpFrame = 0
    const node = headingElement(heading.id)
    if (node) node.scrollIntoView({ block: 'start' })
    else if (mounted?.tiled && performance.now() < deadline)
      jumpFrame = requestAnimationFrame(reveal)
  }
  reveal()
}

watch(() => props.outline, updateOutline, { flush: 'post' })

function selectImage(event: MouseEvent) {
  const target = event.target as Element
  const card = target.closest('ne-card[data-card-name="image"]')
  const src = card && mounted?.instance.kernel.model.document.getNodeById(card.id)?.attrs.value.src
  selectedImage.value = src && localImage.test(src) && !target.closest('button') ? src : ''
  if (selectedImage.value && (props.reading || event.detail === 2)) {
    event.preventDefault()
    event.stopPropagation()
    emit('preview', selectedImage.value)
  }
}

function enterBody(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return
  event.preventDefault()
  focusBody()
}

function focusBody() {
  if (!props.reading && !fault.value) mounted?.instance.execCommand('focus', 'start')
}

async function retry(id: string) {
  retrying.value = true
  try {
    await mounted?.images.retry(id)
  } finally {
    retrying.value = false
  }
}

function initialize() {
  fault.value = ''
  try {
    mounted = mountLake(
      root.value!,
      toolbar.value!,
      scroller.value!,
      props.content,
      props.reading,
      (message) => emit('fail', message),
      (errors) => {
        failures.value = errors
      },
    )
    mounted.instance.on('previewImgs', (images, index) => {
      if (props.front === false || !root.value?.isConnected) return
      const src = images[index]?.src
      if (src && localImage.test(src)) emit('preview', src)
    })
    if (!props.reading) {
      mounted.instance.on('contentchange', contentChanged)
      if (!props.content) focusBody()
    }
    updateOutline()
  } catch (error) {
    fault.value = '编辑器无法打开，原文已保留。' + String(error)
    emit('fail', fault.value)
  }
}

function stopTracking() {
  cancelJump()
  cancelAnimationFrame(frame)
  frame = 0
  window.clearTimeout(outlineTimer)
  selectedImage.value = ''
}

function dispose() {
  stopTracking()
  mounted?.destroy()
  mounted = undefined
}

onMounted(initialize)
onBeforeUnmount(dispose)
watch(
  () => props.front,
  (visible) => {
    if (!visible) stopTracking()
    else if (scrolled && scroller.value) scroller.value.scrollTop = 0
  },
  { flush: 'post' },
)

// A retired, untouched text document may lend its editor to a different note.
// Lake resets the model and undo history, and emits one synchronous change.
function canReplace(content: string) {
  return !edited && mounted?.acceptsText(content)
}

watch(
  () => props.pageId,
  () => {
    stopTracking()
    resetting = true
    try {
      mounted!.instance.setDocument('text/lake', props.content || '<p></p>')
      current.value = 0
      updateOutline()
    } catch {
      dispose()
      initialize()
    } finally {
      resetting = false
    }
  },
  { flush: 'post' },
)

// Large models, partially uploaded cards and oversized decoded images must
// not stay alive in the background when switching to another document.
function reusable() {
  if (!mounted || props.reading || failures.value.length || props.content.length > MAX_CACHED_CHARS)
    return false
  if (root.value!.getElementsByTagName('*').length > 5000) return false
  let pixels = 0
  for (const image of root.value!.getElementsByTagName('img')) {
    if (image.hasAttribute('src') && !image.complete) return false
    pixels += image.naturalWidth * image.naturalHeight
  }
  return pixels <= 8000000
}

function snapshot() {
  if (!mounted || fault.value) throw new Error(fault.value || '编辑器尚未就绪')
  return mounted.snapshot()
}

defineExpose({
  snapshot,
  focusTitle: () => titleField.value?.select(),
  focusBody,
  reusable,
  canReplace,
})
</script>

<template>
  <div ref="toolbar" v-show="!reading" class="toolbar-slot"></div>
  <div v-if="failures.length" class="image-failure" role="alert">
    <span>{{ failures.length }} 张图片未写入，{{ failures[0].message }}</span>
    <button
      v-if="failures[0].canRetry"
      class="small-button"
      :disabled="retrying"
      @click="retry(failures[0].id)"
    >
      {{ retrying ? '写入中…' : '重试' }}
    </button>
    <button
      class="small-button"
      :disabled="retrying"
      @click="mounted?.images.remove(failures[0].id)"
    >
      移除图片
    </button>
  </div>
  <div class="writing" :class="{ 'with-outline': outline }">
    <div
      ref="scroller"
      class="page-scroll"
      @scroll.passive="onScroll"
      @wheel.passive="cancelJump"
      @pointerdown="cancelJump"
      @keydown="cancelJump"
    >
      <article>
        <h1 v-if="reading" class="page-title">{{ title || '未命名文档' }}</h1>
        <input
          v-else
          ref="titleField"
          :value="title"
          class="page-title"
          placeholder="请输入标题"
          aria-label="文档标题"
          @input="emit('title', ($event.target as HTMLInputElement).value)"
          @keydown.enter="enterBody"
        />
        <div v-if="fault" role="alert">{{ fault }}</div>
        <div ref="root" class="lake-root" @click.capture="selectImage"></div>
      </article>
    </div>
    <nav v-if="outline" class="outline" aria-label="文档大纲">
      <strong>大纲</strong>
      <span v-if="!headings.length">暂无标题</span>
      <button
        v-for="(item, i) in headings"
        :key="item.id"
        :title="item.title"
        :class="{ here: current === i }"
        :style="{ paddingLeft: (item.level - 1) * 12 + 'px' }"
        @click="jumpTo(item, i)"
      >
        {{ item.title }}
      </button>
    </nav>
    <button
      v-if="selectedImage && !reading"
      class="small-button preview-img"
      @click="emit('preview', selectedImage)"
    >
      <ScanSearch :size="16" />预览图片
    </button>
  </div>
</template>

<style scoped>
.image-failure {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 20px;
  font-size: 13px;
  border-bottom: 1px solid var(--line);
  background: var(--panel);
}
.image-failure span {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>

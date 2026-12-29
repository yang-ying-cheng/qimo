<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { Minus, Plus, Maximize, X } from 'lucide-vue-next'
import { localImage, type ImageInfo } from '../lakeImages'

const props = defineProps<{ src: string }>()
const emit = defineEmits<{ close: [] }>()
const dialog = ref<HTMLElement>()
const image = ref<HTMLImageElement>()
const original = ref(false)
const failed = ref(false)
const loaded = ref(false)
const attempt = ref(0)
const zoom = ref(1)
const offset = ref({ x: 0, y: 0 })
const dimensions = ref<ImageInfo>()
const viewportHeight = ref(innerHeight)
const tileError = ref(false)
const source = computed(() =>
  props.src.replace('/images/', original.value ? '/originals/' : '/preview/'),
)
const frame = computed(() => {
  const size = dimensions.value
  return {
    width: size ? size.width * zoom.value + 'px' : undefined,
    height: size ? size.height * zoom.value + 'px' : undefined,
    transform: `translate(calc(-50% + ${offset.value.x}px), calc(-50% + ${offset.value.y}px))`,
  }
})
let drag: { x: number; y: number } | undefined

// Keep the scaled preview visible while detail tiles load. Mount only the visible rows
// plus one on either side. Fitting a 100k-pixel screenshot never requests every tile.
const tiles = computed(() => {
  const size = dimensions.value
  if (!size?.tileHeight || original.value || !loaded.value || tileError.value) return []
  const { height, tileHeight, id } = size
  const visible = viewportHeight.value / zoom.value
  const displayHeight = height * zoom.value * devicePixelRatio
  if (visible > 5 * tileHeight || displayHeight <= (image.value?.naturalHeight ?? 0)) return []

  const top = (height - visible) / 2 - offset.value.y / zoom.value
  const first = Math.max(0, Math.floor(top / tileHeight) - 1)
  const end = Math.min(Math.ceil(height / tileHeight), Math.ceil((top + visible) / tileHeight) + 1)
  const rows = []
  for (let index = first; index < end; index++) {
    const y = index * tileHeight
    rows.push({
      src: `qimo://localhost/tiles/${id}/${index}`,
      top: (y / height) * 100 + '%',
      height: (Math.min(tileHeight, height - y) / height) * 100 + '%',
    })
  }
  return rows
})

function fitScale() {
  if (!dimensions.value) return 1
  return Math.min(
    1,
    (innerWidth * 0.92) / dimensions.value.width,
    (innerHeight * 0.82) / dimensions.value.height,
  )
}

function fit() {
  viewportHeight.value = innerHeight
  zoom.value = fitScale()
  offset.value = { x: 0, y: 0 }
}

function ready() {
  const element = image.value!
  dimensions.value ??= { id: 0, width: element.naturalWidth, height: element.naturalHeight }
  loaded.value = true
  fit()
}

async function loadDimensions() {
  const id = localImage.exec(props.src)?.[1]
  if (!id) return
  try {
    const info = await invoke<ImageInfo>('get_image_info', { id: Number(id) })
    if (dimensions.value) zoom.value *= dimensions.value.width / info.width
    dimensions.value = info
  } catch {
    // Dimension lookup is optional. The standalone preview still supports zoom and pan.
  }
}

function scale(target: number, x = 0, y = 0) {
  const next = Math.max(Math.min(fitScale(), 0.1), Math.min(10, target))
  const ratio = next / zoom.value
  offset.value = {
    x: x - (x - offset.value.x) * ratio,
    y: y - (y - offset.value.y) * ratio,
  }
  zoom.value = next
}

// Keep the pixel under the pointer fixed during trackpad and mouse-wheel zoom.
function wheel(event: WheelEvent) {
  const factor = Math.exp(
    -Math.max(-100, Math.min(100, event.deltaY)) * (event.ctrlKey ? 0.01 : 0.002),
  )
  scale(zoom.value * factor, event.clientX - innerWidth / 2, event.clientY - innerHeight / 2)
}

function start(event: PointerEvent) {
  image.value?.setPointerCapture(event.pointerId)
  drag = { x: event.clientX - offset.value.x, y: event.clientY - offset.value.y }
}

function move(event: PointerEvent) {
  if (drag) offset.value = { x: event.clientX - drag.x, y: event.clientY - drag.y }
}

function reload(showOriginal: boolean) {
  original.value = showOriginal
  loaded.value = false
  failed.value = false
  tileError.value = false
  attempt.value++
}

function key(event: KeyboardEvent) {
  if (event.key === 'Escape') emit('close')
  else if (event.key === '+' || event.key === '=') scale(zoom.value * 1.25)
  else if (event.key === '-') scale(zoom.value / 1.25)
  else if (event.key === '0') fit()
  else return
  event.preventDefault()
  event.stopPropagation()
}

onMounted(() => {
  dialog.value?.focus({ preventScroll: true })
  window.addEventListener('resize', fit)
  void loadDimensions()
})
onBeforeUnmount(() => window.removeEventListener('resize', fit))
</script>

<template>
  <div
    ref="dialog"
    class="lightbox"
    role="dialog"
    aria-modal="true"
    aria-label="图片预览"
    tabindex="-1"
    @click.self="emit('close')"
    @wheel.prevent="wheel"
    @keydown="key"
  >
    <div class="image-frame" :style="frame" :class="{ loaded }">
      <img
        :key="attempt"
        ref="image"
        :src="source"
        :alt="original ? '原图' : '高清预览'"
        draggable="false"
        @load="ready"
        @error="failed = true"
        @dblclick="zoom === 1 ? fit() : scale(1)"
        @pointerdown.prevent="start"
        @pointermove="move"
        @lostpointercapture="drag = undefined"
      />
      <img
        v-for="tile in tiles"
        :key="tile.src"
        class="tile"
        :src="tile.src"
        alt=""
        draggable="false"
        :style="{ top: tile.top, height: tile.height }"
        @load="($event.target as Element).classList.add('loaded')"
        @error="tileError = true"
      />
    </div>
    <div v-if="tileError" class="tile-error" role="status">
      高清切片读取失败
      <button class="text" @click="tileError = false">重试</button>
    </div>
    <div v-if="!loaded" role="status">
      <template v-if="failed">
        图片读取失败
        <button class="text" @click="reload(original)">重试</button>
      </template>
      <template v-else>正在读取图片…</template>
    </div>
    <button class="exit" aria-label="关闭图片预览" @click="emit('close')"><X /></button>
    <div class="controls">
      <button aria-label="缩小" :disabled="!loaded" @click="scale(zoom / 1.25)"><Minus /></button>
      <button class="percent" aria-label="原始尺寸" :disabled="!loaded" @click="scale(1)">
        {{ loaded ? Math.round(zoom * 100) + '%' : '—' }}
      </button>
      <button aria-label="放大" :disabled="!loaded" @click="scale(zoom * 1.25)"><Plus /></button>
      <button aria-label="适应窗口" :disabled="!loaded" @click="fit"><Maximize /></button>
      <button class="text" @click="reload(!original)">
        {{ original ? '高清预览' : '查看原图' }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.lightbox {
  position: fixed;
  inset: 0;
  z-index: 5000;
  display: grid;
  place-items: center;
  overflow: hidden;
  outline: none;
  color: white;
  background: #101115e8;
  user-select: none;
  -webkit-user-select: none;
}
.image-frame {
  position: absolute;
  left: 50%;
  top: 50%;
  visibility: hidden;
}
.image-frame.loaded,
.tile.loaded {
  visibility: visible;
}
.tile {
  position: absolute;
  left: 0;
  pointer-events: none;
  visibility: hidden;
}
.tile-error {
  position: absolute;
  top: 24px;
  background: #15171cdc;
  border-radius: 8px;
  padding-inline: 12px;
}
img {
  display: block;
  width: 100%;
  height: 100%;
  max-width: none;
  max-height: none;
  cursor: grab;
  touch-action: none;
  background: repeating-conic-gradient(#dedede 0 25%, #fff 0 50%) 0 0 / 20px 20px;
}
img:active {
  cursor: grabbing;
}
.controls,
.exit {
  position: absolute;
  background: var(--paper);
  color: var(--ink);
  border-radius: 10px;
}
.exit {
  right: 24px;
  top: 24px;
}
.controls {
  bottom: 24px;
  display: flex;
  align-items: center;
  padding: 3px;
}
button {
  display: inline-grid;
  place-items: center;
  width: 38px;
  height: 38px;
  background: transparent;
  border: none;
  color: inherit;
  border-radius: 7px;
  cursor: pointer;
}
button:hover {
  background: var(--hover);
}
button:disabled {
  opacity: 0.55;
}
.percent {
  width: 56px;
  font-variant-numeric: tabular-nums;
}
.text {
  width: auto;
  padding-inline: 12px;
}
svg {
  width: 18px;
}
</style>

import React, { useCallback, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { ChevronLeft, ChevronRight, Minus, Plus, Maximize, X } from 'lucide-react'
import { localImage, type Crop, type ImageGallery, type ImageInfo, type ImageView } from '../lakeImages'
import './ImagePreview.css'

interface Props extends ImageView {
  index: number
  count: number
  onSelect(index: number): void
  onClose(): void
}

interface View {
  x: number
  y: number
  width?: number
}

interface Area {
  left: number
  top: number
  width: number
  height: number
}

function validCrop(rect?: Crop): Crop {
  if (Array.isArray(rect) && rect.length === 4 && rect.every(Number.isFinite)) {
    const [left, top, right, bottom] = rect
    if (left >= 0 && left < right && right <= 1 && top >= 0 && top < bottom && bottom <= 1)
      return rect
  }
  return [0, 0, 1, 1]
}

// Keep the scaled preview visible while detail tiles load. Mount only the visible rows
// plus one on either side. Fitting a 100k-pixel screenshot never requests every tile.
function visibleTiles(
  size: ImageInfo,
  area: Area,
  viewport: { width: number; height: number },
  view: View,
  rotation: number,
  zoom: number,
  naturalHeight: number,
) {
  const { height, tileHeight, id } = size
  if (!tileHeight || height * zoom * devicePixelRatio <= naturalHeight) return []
  const sideways = rotation % 180 !== 0
  const { width: vw, height: vh } = viewport
  const visible = (sideways ? vw : vh) / zoom
  if (Math.min(visible, area.height) > 5 * tileHeight) return []

  // Project the screen's center back onto the original image's row axis.
  const crossPan = sideways ? view.y : view.x
  if (2 * Math.abs(crossPan) >= (sideways ? vh : vw) + area.width * zoom) return []
  const pan = sideways ? view.x : view.y
  const delta = (rotation >= 180 ? -pan : pan) / zoom
  const top = area.top + (area.height - visible) / 2 - delta
  const bottom = area.top + area.height
  if (top >= bottom || top + visible <= area.top) return []
  const first = Math.max(Math.floor(area.top / tileHeight), Math.floor(top / tileHeight) - 1)
  const end = Math.min(Math.ceil(bottom / tileHeight), Math.ceil((top + visible) / tileHeight) + 1)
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
}

function windowSize() {
  return { width: innerWidth, height: innerHeight }
}

export default function ImagePreview({
  images,
  index: start,
  onClose,
}: ImageGallery & { onClose(): void }) {
  const [index, setIndex] = useState(start)
  // Mount just the current occurrence. Late metadata, tiles and zoom from
  // the previous image must never affect the new one, even for repeated URLs.
  return (
    <PreviewFrame
      key={index}
      {...images[index]}
      index={index}
      count={images.length}
      onSelect={setIndex}
      onClose={onClose}
    />
  )
}

function PreviewFrame({ src, crop, rotation: angle = 0, index, count, onSelect, onClose }: Props) {
  const dialog = useRef<HTMLDivElement>(null)
  const drag = useRef<{ x: number; y: number }>()
  const [original, setOriginal] = useState(false)
  const [failed, setFailed] = useState(false)
  const [naturalHeight, setNaturalHeight] = useState(0)
  const [attempt, setAttempt] = useState(0)
  const [view, setView] = useState<View>({ x: 0, y: 0 })
  const [size, setSize] = useState<ImageInfo>({ id: 0, width: 1, height: 1 })
  const [viewport, setViewport] = useState(windowSize)
  const [tileError, setTileError] = useState(false)
  const loaded = naturalHeight > 0
  const source = localImage.test(src)
    ? src.replace('/images/', original ? '/originals/' : '/preview/')
    : src

  // Lake stores the crop in unrotated source coordinates and turns counterclockwise.
  const rotation = original || angle % 90 !== 0 ? 0 : ((angle % 360) + 360) % 360
  const sideways = rotation % 180 !== 0
  const [left, top, right, bottom] = validCrop(original ? undefined : crop)
  const area = {
    left: left * size.width,
    top: top * size.height,
    width: (right - left) * size.width,
    height: (bottom - top) * size.height,
  }
  const fitScale = Math.min(
    1,
    (viewport.width * 0.92) / (sideways ? area.height : area.width),
    (viewport.height * 0.82) / (sideways ? area.width : area.height),
  )
  // A manual zoom is stored in CSS pixels so a late get_image_info result cannot move it.
  const zoom = view.width === undefined ? fitScale : view.width / size.width
  const frame = {
    width: area.width * zoom,
    height: area.height * zoom,
    transform: `translate(calc(-50% + ${view.x}px), calc(-50% + ${view.y}px)) rotate(${-rotation}deg)`,
  }
  const plane = {
    left: -area.left * zoom,
    top: -area.top * zoom,
    width: size.width * zoom,
    height: size.height * zoom,
  }
  const tiles =
    loaded && !original && !tileError
      ? visibleTiles(size, area, viewport, view, rotation, zoom, naturalHeight)
      : []

  function fit() {
    setViewport(windowSize())
    setView({ x: 0, y: 0 })
  }

  function ready(event: React.SyntheticEvent<HTMLImageElement>) {
    const { naturalWidth, naturalHeight } = event.currentTarget
    setSize((current) =>
      current.id ? current : { id: 0, width: naturalWidth, height: naturalHeight },
    )
    setNaturalHeight(naturalHeight)
    fit()
  }

  useLayoutEffect(() => {
    dialog.current!.focus({ preventScroll: true })
    window.addEventListener('resize', fit)
    const id = localImage.exec(src)?.[1]
    if (id) {
      // Dimension lookup is optional. Standalone previews still support zoom and pan.
      invoke<ImageInfo>('get_image_info', { id: Number(id) })
        .then(setSize)
        .catch(() => {})
    }
    return () => window.removeEventListener('resize', fit)
  }, [src])

  const scale = useCallback(
    (factor: number, x = 0, y = 0) => {
      setView((current) => {
        const zoom = current.width === undefined ? fitScale : current.width / size.width
        const next = Math.max(Math.min(fitScale, 0.1), Math.min(10, zoom * factor))
        const ratio = next / zoom
        return {
          x: x - (x - current.x) * ratio,
          y: y - (y - current.y) * ratio,
          width: next * size.width,
        }
      })
    },
    [size.width, fitScale],
  )

  useLayoutEffect(() => {
    const element = dialog.current!
    // Keep the pixel under the pointer fixed during trackpad and mouse-wheel zoom.
    function wheel(event: WheelEvent) {
      event.preventDefault()
      const factor = Math.exp(
        -Math.max(-100, Math.min(100, event.deltaY)) * (event.ctrlKey ? 0.01 : 0.002),
      )
      scale(factor, event.clientX - innerWidth / 2, event.clientY - innerHeight / 2)
    }
    element.addEventListener('wheel', wheel, { passive: false })
    return () => element.removeEventListener('wheel', wheel)
  }, [scale])

  function start(event: React.PointerEvent<HTMLImageElement>) {
    event.preventDefault()
    event.currentTarget.setPointerCapture(event.pointerId)
    drag.current = { x: event.clientX - view.x, y: event.clientY - view.y }
  }

  function move(event: React.PointerEvent<HTMLImageElement>) {
    if (!drag.current) return
    const x = event.clientX - drag.current.x
    const y = event.clientY - drag.current.y
    setView((current) => ({ ...current, x, y }))
  }

  function reload(showOriginal: boolean) {
    setOriginal(showOriginal)
    setNaturalHeight(0)
    setFailed(false)
    setTileError(false)
    setAttempt(attempt + 1)
    drag.current = undefined
  }

  function key(event: React.KeyboardEvent) {
    if (event.key === 'Escape') onClose()
    else if (event.key === 'ArrowLeft') onSelect(Math.max(0, index - 1))
    else if (event.key === 'ArrowRight') onSelect(Math.min(count - 1, index + 1))
    else if (event.key === '+' || event.key === '=') scale(1.25)
    else if (event.key === '-') scale(1 / 1.25)
    else if (event.key === '0') fit()
    else return
    event.preventDefault()
    event.stopPropagation()
  }

  return (
    <div
      ref={dialog}
      className="lightbox"
      role="dialog"
      aria-modal="true"
      aria-label="图片预览"
      tabIndex={-1}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
      onKeyDown={key}
    >
      <div className={loaded ? 'image-frame loaded' : 'image-frame'} style={frame}>
        <div className="image-plane" style={plane}>
          <img
            key={attempt}
            src={source}
            alt={original ? '原图' : '高清预览'}
            draggable={false}
            onLoad={ready}
            onError={() => setFailed(true)}
            onDoubleClick={() => (zoom === 1 ? fit() : scale(1 / zoom))}
            onPointerDown={start}
            onPointerMove={move}
            onLostPointerCapture={() => {
              drag.current = undefined
            }}
          />
          {tiles.map((tile) => (
            <img
              key={tile.src}
              className="tile"
              src={tile.src}
              alt=""
              draggable={false}
              style={{ top: tile.top, height: tile.height }}
              onLoad={(event) => event.currentTarget.classList.add('loaded')}
              onError={() => setTileError(true)}
            />
          ))}
        </div>
      </div>
      {tileError && (
        <div className="tile-error" role="status">
          高清切片读取失败
          <button className="text" onClick={() => setTileError(false)}>
            重试
          </button>
        </div>
      )}
      {!loaded && (
        <div role="status">
          {failed ? (
            <>
              图片读取失败
              <button className="text" onClick={() => reload(original)}>
                重试
              </button>
            </>
          ) : (
            '正在读取图片…'
          )}
        </div>
      )}
      <button className="exit" aria-label="关闭图片预览" onClick={onClose}>
        <X />
      </button>
      <div className="controls">
        {count > 1 && (
          <div className="image-navigation">
            <button
              aria-label="上一张"
              title="上一张（←）"
              disabled={index === 0}
              onClick={() => onSelect(index - 1)}
            >
              <ChevronLeft />
            </button>
            <span aria-live="polite">{index + 1} / {count}</span>
            <button
              aria-label="下一张"
              title="下一张（→）"
              disabled={index === count - 1}
              onClick={() => onSelect(index + 1)}
            >
              <ChevronRight />
            </button>
          </div>
        )}
        <button aria-label="缩小" disabled={!loaded} onClick={() => scale(1 / 1.25)}>
          <Minus />
        </button>
        <button
          className="percent"
          aria-label="原始尺寸"
          disabled={!loaded}
          onClick={() => scale(1 / zoom)}
        >
          {loaded ? Math.round(zoom * 100) + '%' : '—'}
        </button>
        <button aria-label="放大" disabled={!loaded} onClick={() => scale(1.25)}>
          <Plus />
        </button>
        <button aria-label="适应窗口" disabled={!loaded} onClick={fit}>
          <Maximize />
        </button>
        <button className="text" onClick={() => reload(!original)}>
          {original ? '高清预览' : '查看原图'}
        </button>
      </div>
    </div>
  )
}

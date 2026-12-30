import React, { useCallback, useLayoutEffect, useRef, useState } from 'react'
import { Maximize, Minus, Plus, RotateCcw, X } from 'lucide-react'
import type { Crop as Rect } from '../lakeImages'
import './ImageCrop.css'

interface Props {
  src: string
  width: number
  height: number
  rotation: number
  crop: Rect
  onApply(crop: Rect): void
  onClose(): void
}

const handles = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w']

// Lake stores normalized coordinates before rotation, with positive angles counterclockwise.
function rotate(rect: Rect, angle: number): Rect {
  let result = rect
  for (let i = 0; i < (angle + 360) % 360; i += 90) {
    const [l, t, r, b] = result
    result = [t, 1 - r, b, 1 - l]
  }
  return result
}

function clamp(n: number, min: number, max: number) {
  return Math.max(min, Math.min(max, n))
}

export default function ImageCrop(props: Props) {
  const { rotation, src, onClose } = props
  const swapped = rotation % 180 !== 0
  const width = swapped ? props.height : props.width
  const height = swapped ? props.width : props.height
  const dialog = useRef<HTMLDialogElement>(null)
  const viewport = useRef<HTMLDivElement>(null)
  const stage = useRef<HTMLDivElement>(null)
  const drag = useRef<{ rect: Rect; part: string; x: number; y: number }>()
  const [view, setView] = useState({ zoom: 1, left: 0, top: 0 })
  const [loaded, setLoaded] = useState(false)
  const [failed, setFailed] = useState(false)
  const [initial] = useState(() => rotate(props.crop, rotation))
  const [crop, setCrop] = useState(initial)
  const { zoom } = view
  const [l, t, r, b] = crop
  const full = !l && !t && r === 1 && b === 1
  const size = Math.round((r - l) * width) + ' × ' + Math.round((b - t) * height)
  const selection = {
    left: l * 100 + '%',
    top: t * 100 + '%',
    right: (1 - r) * 100 + '%',
    bottom: (1 - b) * 100 + '%',
  }
  const [left, top, right, bottom] = crop.map((value) => value * 100 + '%')
  const hole = `${left} ${top}, ${left} ${bottom}, ${right} ${bottom}, ${right} ${top}, ${left} ${top}`
  const clipPath = `polygon(evenodd, 0 0, 100% 0, 100% 100%, 0 100%, 0 0, ${hole})`

  function apply() {
    if (!loaded) return
    // Avoid a spurious undo entry from a 1 - (1 - x) round trip.
    const unchanged = crop.every((value, i) => value === initial[i])
    props.onApply(unchanged ? props.crop : rotate(crop, -rotation))
  }

  const fit = useCallback(() => {
    const element = viewport.current!
    return Math.min(1, (element.clientWidth - 32) / width, (element.clientHeight - 32) / height)
  }, [width, height])

  const scale = useCallback(
    (target: number, event?: WheelEvent) => {
      const element = viewport.current!
      const frame = element.getBoundingClientRect()
      const x = event ? event.clientX - frame.left : element.clientWidth / 2
      const y = event ? event.clientY - frame.top : element.clientHeight / 2
      const image = stage.current!.getBoundingClientRect()
      const px = (frame.left + x - image.left) / image.width
      const py = (frame.top + y - image.top) / image.height
      const zoom = clamp(target, fit(), 8)
      setView({ zoom, left: 16 + px * width * zoom - x, top: 16 + py * height * zoom - y })
    },
    [fit, width, height],
  )

  useLayoutEffect(() => {
    const modal = dialog.current!
    modal.showModal()
    const element = viewport.current!
    element.focus({ preventScroll: true })
    // Avoid opening tall screenshots as a strip too narrow to grab.
    const zoom = Math.min(1, Math.max(fit(), 160 / Math.min(width, height)))
    const [l, t, r, b] = initial
    const full = !l && !t && r === 1 && b === 1
    setView({
      zoom,
      left: full ? 0 : 16 + ((l + r) * width * zoom - element.clientWidth) / 2,
      top: full ? 0 : 16 + ((t + b) * height * zoom - element.clientHeight) / 2,
    })
    function wheel(event: WheelEvent) {
      if (!event.ctrlKey && !event.metaKey) return
      event.preventDefault()
      const current = stage.current!.getBoundingClientRect().width / width
      scale(current * Math.exp(-event.deltaY * 0.01), event)
    }
    element.addEventListener('wheel', wheel, { passive: false })
    return () => {
      element.removeEventListener('wheel', wheel)
      modal.close()
    }
  }, [fit, initial, width, height, scale])

  useLayoutEffect(() => {
    viewport.current!.scrollTo(view.left, view.top)
  }, [view])

  function adjust(rect: Rect, part: string, dx: number, dy: number) {
    const [l, t, r, b] = rect
    if (part === 'move') {
      const x = clamp(dx, -l, 1 - r)
      const y = clamp(dy, -t, 1 - b)
      setCrop([l + x, t + y, r + x, b + y])
      return
    }
    setCrop([
      part.includes('w') ? clamp(l + dx, 0, r - 1 / width) : l,
      part.includes('n') ? clamp(t + dy, 0, b - 1 / height) : t,
      part.includes('e') ? clamp(r + dx, l + 1 / width, 1) : r,
      part.includes('s') ? clamp(b + dy, t + 1 / height, 1) : b,
    ])
  }

  function start(event: React.PointerEvent<HTMLDivElement>) {
    event.preventDefault()
    if (event.button !== 0 || !loaded || drag.current) return
    viewport.current!.focus({ preventScroll: true })
    const box = event.currentTarget.getBoundingClientRect()
    drag.current = {
      rect: crop,
      part: (event.target as HTMLElement).dataset.part ?? '',
      x: (event.clientX - box.left) / box.width,
      y: (event.clientY - box.top) / box.height,
    }
    event.currentTarget.setPointerCapture(event.pointerId)
  }

  function move(event: React.PointerEvent<HTMLDivElement>) {
    const origin = drag.current
    if (!origin || !event.currentTarget.hasPointerCapture(event.pointerId)) return
    const box = event.currentTarget.getBoundingClientRect()
    const x = (event.clientX - box.left) / box.width
    const y = (event.clientY - box.top) / box.height
    if (origin.part) {
      adjust(origin.rect, origin.part, x - origin.x, y - origin.y)
      return
    }

    const endX = clamp(x, 0, 1)
    const endY = clamp(y, 0, 1)
    if (Math.abs(endX - origin.x) * width >= 1 && Math.abs(endY - origin.y) * height >= 1) {
      setCrop([
        Math.min(endX, origin.x),
        Math.min(endY, origin.y),
        Math.max(endX, origin.x),
        Math.max(endY, origin.y),
      ])
    }
  }

  function key(event: React.KeyboardEvent) {
    event.stopPropagation()
    const step = event.shiftKey ? 10 : 1
    const dx = event.key === 'ArrowLeft' ? -step : event.key === 'ArrowRight' ? step : 0
    const dy = event.key === 'ArrowUp' ? -step : event.key === 'ArrowDown' ? step : 0
    if (dx || dy) adjust(crop, event.altKey ? 'se' : 'move', dx / width, dy / height)
    else if (event.key === '+' || event.key === '=') scale(zoom * 1.25)
    else if (event.key === '-') scale(zoom / 1.25)
    else if (event.key === '0') scale(fit())
    else if (event.key === 'Enter' && event.target === viewport.current) apply()
    else return
    event.preventDefault()
  }

  return (
    <dialog
      ref={dialog}
      className="image-crop"
      aria-label="裁剪图片"
      onCancel={(event) => {
        event.preventDefault()
        onClose()
      }}
      onKeyDown={key}
    >
      <header>
        <strong>裁剪图片</strong>
        <span>{size} px</span>
        <button className="small-button" aria-label="关闭裁剪" onClick={onClose}>
          <X />
        </button>
      </header>
      <div
        ref={viewport}
        className="viewport"
        aria-label="方向键移动选区，按住 Option 调整大小，按住 Shift 每次调整 10 像素"
        tabIndex={0}
      >
        <div className="canvas">
          <div
            ref={stage}
            className="stage"
            style={{ width: width * zoom, height: height * zoom }}
            onPointerDown={start}
            onPointerMove={move}
            onLostPointerCapture={() => {
              drag.current = undefined
            }}
          >
            <div className="image">
              <img
                src={src.replace('/images/', '/preview/')}
                alt="裁剪预览"
                draggable={false}
                style={{
                  width: props.width * zoom,
                  height: props.height * zoom,
                  transform: `translate(-50%, -50%) rotate(${-rotation}deg)`,
                }}
                onLoad={() => setLoaded(true)}
                onError={() => setFailed(true)}
              />
              {!full && <div className="shade" style={{ clipPath }} />}
            </div>
            {loaded && (
              <div className="selection" data-part={full ? '' : 'move'} style={selection}>
                {handles.map((part) => (
                  <i
                    key={part}
                    data-part={part}
                    style={{
                      left: part.includes('w') ? '0%' : part.includes('e') ? '100%' : '50%',
                      top: part.includes('n') ? '0%' : part.includes('s') ? '100%' : '50%',
                      cursor: part + '-resize',
                    }}
                  />
                ))}
              </div>
            )}
          </div>
        </div>
        {!loaded && <span role="status">{failed ? '图片读取失败' : '正在读取图片…'}</span>}
      </div>
      <footer>
        <button className="small-button" aria-label="缩小" onClick={() => scale(zoom / 1.25)}>
          <Minus />
        </button>
        <button className="small-button percent" title="原始尺寸" onClick={() => scale(1)}>
          {(zoom * 100).toFixed(zoom < 0.01 ? 1 : 0)}%
        </button>
        <button className="small-button" aria-label="放大" onClick={() => scale(zoom * 1.25)}>
          <Plus />
        </button>
        <button className="small-button" aria-label="适应窗口" onClick={() => scale(fit())}>
          <Maximize />
        </button>
        <button className="small-button" onClick={() => setCrop([0, 0, 1, 1])}>
          <RotateCcw />
          重置
        </button>
        <span>拖动框选，⌘ + 滚轮缩放</span>
        <button className="small-button cancel" onClick={onClose}>
          取消
        </button>
        <button className="primary" disabled={!loaded} onClick={apply}>
          完成
        </button>
      </footer>
    </dialog>
  )
}

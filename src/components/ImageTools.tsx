import React, { forwardRef, useImperativeHandle, useLayoutEffect, useRef, useState } from 'react'
import { isWebAddress, visitPage } from '../pageLinks'
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  Check,
  ChevronDown,
  Copy,
  CopyCheck,
  Crop as CropIcon,
  Ellipsis,
  ExternalLink,
  ImageUp,
  Link2,
  Maximize,
  RotateCcw,
  RotateCcwSquare,
  ScanText,
  Trash2,
  Unlink,
} from 'lucide-react'
import type { Lake } from '../lake'
import { localImage, type ImageValue, type ImageView, type Crop } from '../lakeImages'
import ImageCrop from './ImageCrop'
import ImageText from './ImageText'
import { useImageAnchor } from './useImageAnchor'
import './ImageTools.css'

interface Props {
  card: HTMLElement
  editor: Lake
  scroller: HTMLElement
  value: ImageValue
  active: boolean
  onClose(): void
  onFail(message: string): void
  onPreview(image: ImageView): void
  onReplace(file: File): void
}

export interface ImageToolsHandle {
  finishEdit(): void
}

type Menu = 'size' | 'link' | 'align' | 'style' | 'batch' | 'more'
type Size = { width: number | ''; height: number | '' }

const presets = [25, 50, 75, 100]
const alignments = [
  { id: 'left', label: '左对齐', icon: AlignLeft },
  { id: 'center', label: '居中对齐', icon: AlignCenter },
  { id: 'right', label: '右对齐', icon: AlignRight },
] as const
const styles = [
  { id: 'none', label: '无样式' },
  { id: 'stroke', label: '图片描边' },
  { id: 'shadow', label: '图片阴影' },
] as const

function readAlignment(card: HTMLElement) {
  return card.closest('[ne-alignment]')?.getAttribute('ne-alignment') || 'left'
}

export default forwardRef<ImageToolsHandle, Props>(function ImageTools(props, ref) {
  const { editor, card, value, active, onFail, onPreview, onReplace, onClose } = props
  const [menu, setMenu] = useState<Menu>()
  const [modal, setModal] = useState<'crop' | 'text'>()
  const { controls, toolbar, quick, panel, hovering, trigger, schedule } = useImageAnchor(
    props,
    menu,
    dismiss,
    commit,
  )
  const file = useRef<HTMLInputElement>(null)
  const addressField = useRef<HTMLInputElement>(null)
  const [url, setUrl] = useState('')
  const [samePage, setSamePage] = useState(false)
  const [error, setError] = useState('')
  const [draft, setDraft] = useState<Size>({ width: 0, height: 0 })
  const [alignment, setAlignment] = useState(() => readAlignment(card))
  const AlignmentIcon = alignments.find((item) => item.id === alignment)?.icon || AlignLeft
  const original = {
    width: value.original?.width || card.querySelector('img')?.naturalWidth || 1,
    height: value.original?.height || card.querySelector('img')?.naturalHeight || 1,
  }

  function dimensions(rotation = 0, crop: Crop = [0, 0, 1, 1]) {
    const w = Math.max(1, Math.round(original.width * (crop[2] - crop[0])))
    const h = Math.max(1, Math.round(original.height * (crop[3] - crop[1])))
    return rotation % 180 ? { width: h, height: w } : { width: w, height: h }
  }

  const size = dimensions(value.rotation, value.crop)
  const displayWidth = value.width || size.width
  const ratio = size.width / size.height
  const modified =
    !!value.rotation ||
    displayWidth !== original.width ||
    size.width !== original.width ||
    size.height !== original.height

  useLayoutEffect(() => {
    setAlignment(readAlignment(card))
    schedule()
  }, [card, value, schedule])

  useLayoutEffect(() => {
    if (menu === 'link') addressField.current?.select()
  }, [menu])

  function toggle(name: Menu, event: React.MouseEvent<HTMLButtonElement>) {
    if (menu === name) return dismiss()
    if (panel.current?.contains(document.activeElement)) restoreFocus()
    setError('')
    if (name === 'link') {
      setUrl(value.link || '')
      setSamePage(!!value.link && value.linkExternal === false)
    }
    if (name === 'size') resize('width', displayWidth)
    trigger.current = event.currentTarget
    setMenu(name)
  }

  function dismiss() {
    if (panel.current?.contains(document.activeElement)) restoreFocus()
    else setMenu(undefined)
  }

  function restoreFocus() {
    setMenu(undefined)
    if (!card.isConnected || card.closest('[inert]')) return false
    editor.execCommand('focusCard', card.id)
    return true
  }

  function write(patch: Partial<ImageValue>) {
    const node = editor.kernel.model.document.getNodeById(card.id)
    if (!node?.isConnected || node.attrs.value.src !== value.src) return
    // false is a Lake user edit. Keep each operation undoable without duplicating the image.
    editor.execCommand('setCardValue', false, node.id, { ...node.attrs.value, ...patch })
    schedule()
  }

  function update(patch: Partial<ImageValue>) {
    setModal(undefined)
    if (restoreFocus()) write(patch)
  }

  function transform(rotation: number, crop: Crop = [0, 0, 1, 1]) {
    const scale = displayWidth / size.width
    update({
      crop,
      rotation,
      width: Math.max(1, Math.round(dimensions(rotation, crop).width * scale)),
    })
  }

  function resize(axis: 'width' | 'height', input: number) {
    if (!Number.isFinite(input)) {
      setDraft((current) => ({ ...current, [axis]: '' }))
      return
    }
    const pixels = Math.round(input)
    setDraft({
      width: axis === 'width' ? pixels : Math.max(1, Math.round(pixels * ratio)),
      height: axis === 'height' ? pixels : Math.max(1, Math.round(pixels / ratio)),
    })
  }

  function presetWidth(percent: number) {
    return Math.max(1, Math.round((size.width * percent) / 100))
  }

  function scale(percent: number) {
    const width = presetWidth(percent)
    resize('width', width)
    if (width !== displayWidth) write({ width })
  }

  // Apply one edit on Enter or when leaving the popup. Tab between fields keeps
  // the draft intact, and Escape discards it without adding a Lake undo step.
  function commit() {
    if (menu === 'size') {
      if (!draft.width || !panel.current?.querySelector('form')?.checkValidity()) return false
      if (draft.width !== displayWidth) write({ width: draft.width })
    } else if (menu === 'link') {
      const address = url.trim()
      if (address && !isWebAddress(address)) {
        setError('请输入有效的 http 或 https 网址')
        return false
      }
      const external = !samePage
      if (address !== (value.link || '') || (address && external !== value.linkExternal)) {
        write({ link: address || undefined, linkExternal: !address || external })
      }
    }
    return true
  }

  function submit(event?: React.SyntheticEvent) {
    event?.preventDefault()
    if (commit()) restoreFocus()
  }

  useImperativeHandle(ref, () => ({
    finishEdit() {
      if (menu === 'size' || menu === 'link') submit()
    },
  }))

  function visit(event: React.MouseEvent) {
    if (!event.isTrusted || !value.link) return
    const editing = menu === 'link'
    const address = editing ? url.trim() : value.link
    const external = editing ? !samePage : value.linkExternal
    if (editing && !commit()) return
    setMenu(undefined)
    if (address) visitPage(address, external).catch((reason) => onFail(String(reason)))
  }

  function align(id: string) {
    if (!restoreFocus()) return
    editor.execCommand('alignment', id)
    setAlignment(id)
    schedule()
  }

  function batch(patch: Partial<ImageValue>) {
    if (restoreFocus()) editor.kernel.execCommand('cardBatchApply', 'image', patch)
  }

  function preview() {
    const { src, rotation, crop } = value
    onPreview({ src, rotation, crop })
  }

  function copy() {
    setMenu(undefined)
    const range = document.createRange()
    range.selectNode(card)
    if (!editor.execCommand('copy', range)) onFail('图片复制失败')
  }

  function openModal(name: 'crop' | 'text') {
    setMenu(undefined)
    setModal(name)
  }

  function replace(event: React.ChangeEvent<HTMLInputElement>) {
    setMenu(undefined)
    const input = event.currentTarget
    const replacement = input.files?.[0]
    input.value = ''
    if (replacement && card.isConnected) onReplace(replacement)
  }

  function remove() {
    if (!restoreFocus()) return
    editor.execCommand('deleteCard', card.id)
    editor.execCommand('focus', { preventScroll: true })
    onClose()
  }

  return (
    <div ref={controls} className="image-tools" onClick={(event) => event.stopPropagation()}>
      {active && (
        <div
          ref={toolbar}
          className="image-toolbar"
          role="toolbar"
          aria-label="图片工具栏"
          onMouseDown={(event) => event.preventDefault()}
        >
          <button
            data-tip="逆时针旋转90度"
            aria-label="旋转图片"
            onClick={() => transform(((value.rotation || 0) + 90) % 360, value.crop)}
          >
            <RotateCcwSquare />
          </button>
          <button data-tip="裁剪" aria-label="裁剪" onClick={() => openModal('crop')}>
            <CropIcon />
          </button>
          <button aria-expanded={menu === 'size'} onClick={(event) => toggle('size', event)}>
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path d="M2 2.5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1V9h6.5a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1Z M2 5h2 M2 8h1.5 M5.5 14v-2 M9 14v-1.5 M12 14v-2" />
            </svg>
            宽高
          </button>
          <i />
          <button
            data-tip="链接"
            aria-label="图片链接"
            className={value.link ? 'applied' : undefined}
            aria-expanded={menu === 'link'}
            onClick={(event) => toggle('link', event)}
          >
            <Link2 className="link-icon" />
          </button>
          <button
            aria-pressed={!!value.showTitle}
            data-tip={value.showTitle ? '隐藏描述' : '添加描述'}
            onClick={() => update({ showTitle: !value.showTitle })}
          >
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <rect x="2" y="2" width="12" height="6.5" rx="1.5" />
              <path d="M2 11.3h12 M2 14h7" />
            </svg>
            描述
          </button>
          <i />
          <button
            data-tip="对齐方式"
            aria-label="图片对齐方式"
            aria-expanded={menu === 'align'}
            onClick={(event) => toggle('align', event)}
          >
            <AlignmentIcon />
            <ChevronDown className="arrow" />
          </button>
          <button aria-expanded={menu === 'style'} onClick={(event) => toggle('style', event)}>
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path d="M12.5 5h.5A1.5 1.5 0 0 1 14.5 6.5V13a1.5 1.5 0 0 1-1.5 1.5H6.5A1.5 1.5 0 0 1 5 13v-1 M6 11.5l2.5 2.7 M10 11.5l2.5 2.7 M12 9l2.3 2.6" />
              <rect x="1.5" y="1.5" width="10.5" height="10" rx="2" />
            </svg>
            样式
            <ChevronDown className="arrow" />
          </button>
          <button
            data-tip="批量操作图片"
            aria-label="批量应用"
            aria-expanded={menu === 'batch'}
            onClick={(event) => toggle('batch', event)}
          >
            <CopyCheck />
            <ChevronDown className="arrow" />
          </button>
          <i />
          <button
            data-tip="提取图片文字"
            aria-label="提取图片文字"
            onClick={() => openModal('text')}
          >
            <ScanText />
          </button>
          {modified && (
            <>
              <i />
              <button
                data-tip="还原尺寸、旋转和裁剪"
                aria-label="还原图片"
                onClick={() => update({ rotation: 0, crop: [0, 0, 1, 1], width: original.width })}
              >
                <RotateCcw />
              </button>
            </>
          )}
        </div>
      )}
      <div
        ref={quick}
        className={hovering || menu === 'more' ? 'image-quick shown' : 'image-quick'}
        onMouseDown={(event) => event.preventDefault()}
      >
        <button title="预览图片" aria-label="预览图片" onClick={preview}>
          <Maximize />
        </button>
        <i />
        <button aria-label="识别原图文字" title="提取原图文字" onClick={() => openModal('text')}>
          <ScanText />
        </button>
        <i />
        <button
          aria-label="更多图片操作"
          title="更多"
          aria-expanded={menu === 'more'}
          onClick={(event) => toggle('more', event)}
        >
          <Ellipsis />
        </button>
      </div>
      {menu && (
        <div
          ref={panel}
          className={'image-popup ' + menu}
          onMouseDown={(event) => {
            if ((event.target as Element).closest('button')) event.preventDefault()
          }}
        >
          {menu === 'size' && (
            <form onSubmit={submit}>
              <div
                className="fields"
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) submit(event)
                }}
              >
                {(['width', 'height'] as const).map((axis) => (
                  <label key={axis}>
                    {axis === 'width' ? '宽' : '高'}
                    <input
                      aria-label={axis === 'width' ? '宽度' : '高度'}
                      type="number"
                      min="1"
                      max="131072"
                      required
                      value={draft[axis]}
                      onChange={(event) => resize(axis, event.currentTarget.valueAsNumber)}
                    />
                  </label>
                ))}
              </div>
              <div className="presets" role="group" aria-label="缩放比例">
                {presets.map((percent) => (
                  <button
                    type="button"
                    key={percent}
                    aria-pressed={draft.width === presetWidth(percent)}
                    onClick={() => scale(percent)}
                  >
                    {percent}%
                  </button>
                ))}
              </div>
            </form>
          )}
          {menu === 'link' && (
            <form onSubmit={submit}>
              <input
                ref={addressField}
                value={url}
                aria-label="链接地址"
                placeholder="请输入网址"
                onChange={(event) => {
                  setUrl(event.currentTarget.value)
                  setError('')
                }}
              />
              {error && (
                <div className="error" role="alert">
                  {error}
                </div>
              )}
              <label>
                <input
                  checked={samePage}
                  type="checkbox"
                  onChange={(event) => {
                    setSamePage(event.currentTarget.checked)
                    addressField.current?.focus()
                  }}
                />
                在当前页面打开
              </label>
              {value.link && (
                <footer>
                  <button type="button" onClick={visit}>
                    <ExternalLink />
                    打开
                  </button>
                  <button
                    type="button"
                    onClick={() => update({ link: undefined, linkExternal: true })}
                  >
                    <Unlink />
                    移除链接
                  </button>
                </footer>
              )}
            </form>
          )}
          {menu === 'align' &&
            alignments.map(({ id, icon: Icon, label }) => (
              <button key={id} onClick={() => align(id)}>
                <Icon />
                {label}
                {alignment === id && <Check className="check" />}
              </button>
            ))}
          {menu === 'style' &&
            styles.map((item) => (
              <button key={item.id} onClick={() => update({ style: item.id })}>
                {(value.style || 'none') === item.id && <Check />}
                {item.label}
              </button>
            ))}
          {menu === 'batch' && (
            <>
              <button onClick={() => batch({ style: value.style || 'none' })}>
                同步图片样式到全文
              </button>
              <button onClick={() => batch({ width: displayWidth })}>同步图片宽度到全文</button>
            </>
          )}
          {menu === 'more' && (
            <>
              {value.link && (
                <button onClick={visit}>
                  <ExternalLink />
                  打开链接
                </button>
              )}
              <button onClick={copy}>
                <Copy />
                复制图片
              </button>
              <button onClick={() => file.current?.click()}>
                <ImageUp />
                替换图片
              </button>
              <button className="error" onClick={remove}>
                <Trash2 />
                删除图片
              </button>
            </>
          )}
        </div>
      )}
      <input ref={file} type="file" accept="image/*" hidden onChange={replace} />
      {modal === 'crop' && (
        <ImageCrop
          src={value.src}
          {...original}
          rotation={value.rotation || 0}
          crop={value.crop || [0, 0, 1, 1]}
          onApply={(crop) => transform(value.rotation || 0, crop)}
          onClose={() => setModal(undefined)}
        />
      )}
      {modal === 'text' && (
        <ImageText
          id={Number(localImage.exec(value.src)?.[1])}
          onClose={() => setModal(undefined)}
        />
      )}
    </div>
  )
})

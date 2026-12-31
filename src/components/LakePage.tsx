import React, { createRef } from 'react'
import BlockControls from './BlockControls'
import ImageTools, { type ImageToolsHandle } from './ImageTools'
import type { BlockHost } from './useBlockHandle'
import { MAX_CACHED_CHARS, mountLake, readHeadings, type Heading } from '../lake'
import { folderImage, localImage, type FailedImage, type ImageFolder, type ImageGallery, type ImageValue, type ImageView } from '../lakeImages'
import type { OpenMode } from '../note'
import { headingSlug, visitPage } from '../pageLinks'
import { readingTasks } from '../lakeTasks'

export interface PageEvents {
  onTitle(title: string): void
  onChanged(): void
  onTasksSaved?(id: number): void
  onFail(message: string): void
  onPreview(gallery: ImageGallery): void
}

interface Props extends PageEvents {
  folder?: ImageFolder
  onReady?: (baseline: string) => void
  onMarkdownLink?: (url: string, mode: OpenMode) => void
  markdownLinks?: Record<string, string>
  pageId: number
  front: boolean
  title: string
  content: string
  reading: boolean
  outline: boolean
  sidePanel?: React.ReactNode
}

interface State {
  blockHost?: BlockHost
  picture?: { card: HTMLElement; value: ImageValue; active: boolean }
  headings: Heading[]
  fault: string
  failures: FailedImage[]
  retrying: boolean
}

// Lake owns all descendants of root and toolbar, including the selection.
// Its lifetime follows this page, never a title change or an autosave response.
export default class LakePage extends React.PureComponent<Props, State> {
  state: State = { headings: [], fault: '', failures: [], retrying: false }
  private toolbar = createRef<HTMLDivElement>()
  private root = createRef<HTMLDivElement>()
  private scroller = createRef<HTMLDivElement>()
  private outline = createRef<HTMLElement>()
  private highlighted?: HTMLButtonElement
  private titleField = createRef<HTMLInputElement>()
  private imageTools = createRef<ImageToolsHandle>()
  private mounted?: ReturnType<typeof mountLake>
  private tasks?: ReturnType<typeof readingTasks>
  private scrolled = false
  private resetting = false
  private edited = false
  private frame = 0
  private jumpFrame = 0
  private outlineTimer = 0
  private previewOutlineReady = false

  componentDidMount() {
    this.initialize()
  }

  componentDidUpdate(previous: Props) {
    const { front, pageId, outline, content } = this.props
    if (previous.front !== front) {
      if (!front) this.stopTracking()
      else if (this.scrolled && this.scroller.current) this.scroller.current.scrollTop = 0
    }
    if (previous.pageId === pageId) {
      if (previous.outline !== outline) this.updateOutline()
      return
    }

    // Reusing a clean text-only editor resets the model and its history.
    // setDocument emits one synchronous change which is not a user edit.
    this.stopTracking()
    this.previewOutlineReady = false
    this.resetting = true
    try {
      this.mounted!.instance.setDocument('text/lake', content || '<p></p>')
      this.updateOutline()
    } catch {
      this.mounted?.destroy()
      this.mounted = undefined
      this.setState({ blockHost: undefined })
      this.initialize()
    } finally {
      this.resetting = false
    }
  }

  componentWillUnmount() {
    this.cancelTracking()
    this.tasks?.dispose()
    this.mounted?.destroy()
    this.mounted = undefined
  }

  private initialize() {
    const { reading, content } = this.props
    const root = this.root.current!
    const scroller = this.scroller.current!
    try {
      this.mounted = mountLake(
        root,
        this.toolbar.current!,
        scroller,
        content,
        reading,
        this.fail,
        (failures) => this.setState({ failures }),
        this.props.folder,
        this.props.onMarkdownLink,
        this.props.markdownLinks,
      )
      const { instance } = this.mounted
      this.props.onReady?.(this.mounted.serialize().content)
      instance.on('previewImgs', (images, index) => {
        if (!this.props.front || !root.isConnected) return
        const selected = images[index]
        const allowed = this.props.folder ? folderImage : localImage
        if (!selected || !allowed.test(selected.src)) return
        if (!reading) return this.preview(selected)
        const local = images.filter(({ src }) => allowed.test(src))
        this.props.onPreview({ images: local, index: local.indexOf(selected) })
      })
      if (reading && this.props.onTasksSaved) {
        this.tasks = readingTasks(root, instance, this.props.pageId, this.props.onTasksSaved, this.fail)
      } else if (!reading) {
        this.setState({ blockHost: { editor: instance, root, scroller } })
        instance.on('contentchange', this.contentChanged)
        if (!content) this.focusBody()
      }
      this.updateOutline()
    } catch (error) {
      const fault = '编辑器无法打开，原文已保留。' + String(error)
      this.setState({ fault })
      this.fail(fault)
    }
  }

  private fail = (message: string) => {
    if (this.props.front) this.props.onFail(message)
  }

  private cancelTracking() {
    this.cancelJump()
    cancelAnimationFrame(this.frame)
    this.frame = 0
    window.clearTimeout(this.outlineTimer)
  }

  private stopTracking() {
    this.cancelTracking()
    if (this.state.picture) this.closeTools()
  }

  private contentChanged = () => {
    if (this.resetting || !this.props.front || !this.root.current?.isConnected) return
    this.edited = true
    const { picture } = this.state
    if (picture) this.showTools(picture.card, picture.active)
    this.props.onChanged()
    if (!this.props.outline) return
    window.clearTimeout(this.outlineTimer)
    this.outlineTimer = window.setTimeout(this.updateOutline, 300)
  }

  private updateOutline = () => {
    if (!this.props.outline || !this.mounted) {
      this.highlighted = undefined
      return
    }
    // The preview headings are immutable. Reusing them avoids a document
    // traversal each time the user comes back from Info or More.
    if (this.previewOutlineReady) return this.trackScroll()
    const headings = readHeadings(this.mounted.instance)
    this.previewOutlineReady = this.props.reading
    this.setState({ headings }, this.trackScroll)
  }

  private onScroll = () => {
    const top = this.scroller.current?.scrollTop ?? 0
    this.scrolled = top !== 0
    this.mounted?.readingImages?.scroll(top)
    this.trackScroll()
  }

  private trackScroll() {
    if (!this.props.outline || this.frame || this.jumpFrame) return
    this.frame = requestAnimationFrame(() => {
      this.frame = 0
      this.activeHeading()
    })
  }

  private activeHeading() {
    const { mounted } = this
    const { headings } = this.state
    if (!this.scroller.current || !mounted || !headings.length) return
    const { top, left, width } = this.scroller.current.getBoundingClientRect()
    const y = top + 75
    // In virtual mode only a handful of blocks have a DOM node. Find the block at the
    // reading position, then binary-search the complete list of model offsets.
    let offset: number | undefined
    if (mounted.virtual) {
      const block = document
        .elementFromPoint(left + width / 2, y)
        ?.closest('[ne-role="render-unit"]')
      if (block) offset = mounted.instance.kernel.model.document.getNodeById(block.id)?.offset
      if (offset === undefined) return
    }

    let low = 0
    let high = headings.length
    while (low < high) {
      const mid = (low + high) >>> 1
      const item = headings[mid]
      const above =
        offset === undefined
          ? (this.headingElement(item.id)?.getBoundingClientRect().top ?? Infinity) <= y
          : item.offset <= offset
      if (above) low = mid + 1
      else high = mid
    }
    this.highlight(Math.max(0, low - 1))
  }

  // A scroll only changes two buttons. Keep the list and Lake's React tree
  // untouched even when a single wheel gesture crosses hundreds of headings.
  private highlight(index: number) {
    const button = this.outline.current?.getElementsByTagName('button')[index]
    if (button === this.highlighted) return
    this.highlighted?.classList.remove('here')
    button?.classList.add('here')
    this.highlighted = button
  }

  private cancelJump = () => {
    cancelAnimationFrame(this.jumpFrame)
    this.jumpFrame = 0
  }

  private headingElement(id: string) {
    return this.root.current?.querySelector('#' + CSS.escape(id))
  }

  jumpToAnchor(anchor: string) {
    if (!this.mounted) return
    const headings = readHeadings(this.mounted.instance)
    const hash = headingSlug(anchor)
    const index = headings.findIndex(({ title, id }) => id === anchor || headingSlug(title) === hash)
    if (index < 0) return this.fail('未找到对应的标题')
    this.jumpTo(headings[index], index)
  }

  private jumpTo(heading: Heading, index: number) {
    const { mounted } = this
    if (!mounted) return
    this.cancelJump()
    this.highlight(index)
    const { instance } = mounted
    if (!this.props.reading) instance.execCommand('headingUnfold', heading.id)
    if (mounted.virtual) instance.renderer?.scrollByNodeId(heading.id)

    // Wait for the tiled viewer to append a block, without fighting a manual scroll.
    const deadline = performance.now() + 15000
    const reveal = () => {
      this.jumpFrame = 0
      const node = this.headingElement(heading.id)
      if (node) node.scrollIntoView({ block: 'start' })
      else if ((mounted.tiled || mounted.virtual) && performance.now() < deadline)
        this.jumpFrame = requestAnimationFrame(reveal)
    }
    reveal()
  }

  private imageValue(card: HTMLElement) {
    const node = this.mounted?.instance.kernel.model.document.getNodeById(card.id)
    const value = node?.isConnected && node.attrs.value
    const allowed = this.props.folder ? folderImage : localImage
    return value && value.status === 'done' && allowed.test(value.src) ? value : undefined
  }

  private showTools(card: HTMLElement, active: boolean) {
    const value = this.imageValue(card)
    this.setState({ picture: value ? { card, value, active } : undefined })
  }

  private closeTools = () => this.setState({ picture: undefined })

  private preview = (image: ImageView) => {
    this.closeTools()
    if (this.props.front) this.props.onPreview({ images: [image], index: 0 })
  }

  private previewDocument(cardId: string) {
    // The viewer mounts cards lazily. Use the full model and match the
    // occurrence by ID, since the same original can have different crops.
    const model = this.mounted!.instance.kernel.model.document
    const images: ImageView[] = []
    let index = -1
    for (const node of model.getNodesByName('image')) {
      const value = node.attrs.value
      if (!node.isConnected || value?.status !== 'done' || !localImage.test(value.src)) continue
      if (node.id === cardId) index = images.length
      const { src, rotation, crop } = value
      images.push({ src, rotation, crop })
    }
    if (index >= 0) this.props.onPreview({ images, index })
  }

  private selectImage = (event: React.MouseEvent) => {
    const {
      props,
      state: { picture },
    } = this
    if (!props.front) return
    const hover = event.type === 'pointerover'
    // The knowledge-base crop, style and OCR tools rely on database-backed
    // cards. Plain Markdown images only have a destination and alt text.
    if (props.folder && (hover || event.detail !== 2)) return
    if (hover && (props.reading || picture?.active || event.buttons)) return
    const target = event.target as Element
    const card = target.closest<HTMLElement>('ne-card[data-card-name="image"]')
    if (!card) return
    // The viewer wraps even its link button in an anchor. Handle that one click
    // before Lake and WebKit can independently follow the same URL.
    if (props.reading && target.closest('.ne-ui-image-inner-button')) {
      event.preventDefault()
      event.stopPropagation()
      const value = this.imageValue(card)
      if (event.isTrusted && event.button === 0 && value?.link && !card.closest('[inert]')) {
        visitPage(value.link, value.linkExternal).catch((reason) => this.fail(String(reason)))
      }
      return
    }
    if (target.closest('button, .ne-image-title, .ne-ui-image-resizer-handler')) return
    if (props.reading || event.detail === 2) {
      const value = this.imageValue(card)
      if (!value) return
      event.preventDefault()
      event.stopPropagation()
      if (props.reading) return this.previewDocument(card.id)
      this.preview({ src: value.src, rotation: value.rotation, crop: value.crop })
      return
    }
    if (!hover || card !== picture?.card) this.showTools(card, !hover)
  }

  private replaceImage = async (file: File) => {
    const { picture } = this.state
    if (!picture || !this.mounted) return
    const { card, value } = picture
    // Navigation and quit wait for the pending binary upload before snapshotting.
    const write = this.mounted.images.replace(card.id, value.src, file)
    this.contentChanged()
    try {
      await write
    } catch (error) {
      this.fail('替换失败，原图已保留。' + String(error))
    }
  }

  private async retry(id: string) {
    this.setState({ retrying: true })
    try {
      await this.mounted?.images.retry(id)
    } finally {
      this.setState({ retrying: false })
    }
  }

  private enterBody = (event: React.KeyboardEvent) => {
    if (event.key !== 'Enter' || event.nativeEvent.isComposing || event.keyCode === 229) return
    event.preventDefault()
    this.focusBody()
  }

  focusBody() {
    if (!this.props.reading && !this.state.fault)
      this.mounted?.instance.execCommand('focus', 'start')
  }

  focusTitle() {
    this.titleField.current?.select()
  }

  pendingInput(drain?: boolean) {
    if (drain) this.imageTools.current?.finishEdit()
    if (this.tasks) return this.tasks.pendingInput()
    return this.mounted?.pendingInput?.(drain)
  }

  undoMedia() {
    return this.mounted?.undoMedia
  }

  snapshot() {
    if (!this.mounted || this.state.fault) throw new Error(this.state.fault || '编辑器尚未就绪')
    return this.mounted.snapshot()
  }

  canReplace(content: string) {
    return !this.edited && this.mounted?.acceptsText(content)
  }

  // Drop the cache on departure if the model or decoded image budget is exceeded.
  reusable() {
    const { mounted, props } = this
    if (
      !mounted ||
      props.reading ||
      this.state.failures.length ||
      props.content.length > MAX_CACHED_CHARS
    )
      return false
    if (this.root.current!.getElementsByTagName('*').length > 5000) return false
    let pixels = 0
    for (const image of this.root.current!.getElementsByTagName('img')) {
      if (image.hasAttribute('src') && !image.complete) return false
      pixels += image.naturalWidth * image.naturalHeight
    }
    return pixels <= 8000000
  }

  render() {
    const { pageId, title, front, reading, outline, onTitle } = this.props
    const { blockHost, picture, failures, retrying, fault, headings } = this.state
    const first = failures[0]
    return (
      <>
        <div
          ref={this.toolbar}
          style={reading ? { display: 'none' } : undefined}
          className="toolbar-slot"
        />
        {first && (
          <div className="image-failure" role="alert">
            <span>
              {failures.length} 张图片未写入，{first.message}
            </span>
            {first.canRetry && (
              <button
                className="small-button"
                disabled={retrying}
                onClick={() => this.retry(first.id)}
              >
                {retrying ? '写入中…' : '重试'}
              </button>
            )}
            <button
              className="small-button"
              disabled={retrying}
              onClick={() => this.mounted?.images.remove(first.id)}
            >
              移除图片
            </button>
          </div>
        )}
        <div className={'writing' + (outline || this.props.sidePanel ? ' with-outline' : '')}>
          <div
            ref={this.scroller}
            className="page-scroll"
            onScroll={this.onScroll}
            onWheel={this.cancelJump}
            onPointerDown={this.cancelJump}
            onKeyDown={this.cancelJump}
          >
            <article>
              {this.props.folder ? null : reading ? (
                <h1 className="page-title">{title || '未命名文档'}</h1>
              ) : (
                <input
                  ref={this.titleField}
                  value={title}
                  className="page-title"
                  placeholder="请输入标题"
                  aria-label="文档标题"
                  onInput={(event) => onTitle(event.currentTarget.value)}
                  onKeyDown={this.enterBody}
                />
              )}
              {fault && <div role="alert">{fault}</div>}
              <div
                ref={this.root}
                className="lake-root"
                onClickCapture={this.selectImage}
                onPointerOver={this.selectImage}
              />
            </article>
          </div>
          {front && blockHost && <BlockControls key={pageId} {...blockHost} onFail={this.fail} />}
          {this.props.sidePanel}
          {outline && (
            <nav ref={this.outline} className="outline" aria-label="文档大纲">
              <strong>大纲</strong>
              {!headings.length && <span>暂无标题</span>}
              {headings.map((item, i) => (
                <button
                  key={item.id}
                  title={item.title}
                  style={{ paddingLeft: (item.level - 1) * 12 }}
                  onClick={() => this.jumpTo(item, i)}
                >
                  {item.title}
                </button>
              ))}
            </nav>
          )}
          {picture && front && blockHost && (
            <ImageTools
              ref={this.imageTools}
              key={picture.card.id}
              {...picture}
              editor={blockHost.editor}
              scroller={blockHost.scroller}
              onClose={this.closeTools}
              onPreview={this.preview}
              onReplace={this.replaceImage}
              onFail={this.fail}
            />
          )}
        </div>
      </>
    )
  }
}

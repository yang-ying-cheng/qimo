import React, { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { FolderOpen, TriangleAlert } from 'lucide-react'
import { revealPath } from '../batch'
import type { LocalFolder, FolderNavigation } from '../folderTypes'
import type { MarkdownEditor, MarkdownFile, MarkdownInput, Resolution } from '../folderSession'
import LakePage from './LakePage'
import type { ImageGallery } from '../lakeImages'
import { currentNote, type OpenMode } from '../note'
import { followReference, headingOf, isReference, localUrl, modeFor } from '../references'
import { headingSlug, isWebAddress } from '../pageLinks'
import './MarkdownPage.css'

interface Props {
  folder: LocalFolder
  file?: MarkdownFile
  outline: boolean
  editor: React.RefObject<MarkdownEditor>
  onInput: (change?: MarkdownInput) => boolean
  onComposition: (active: boolean) => void
  onResolve: (choice: Resolution) => void
  onOpen: (path: string, anchor?: string) => void
  onPreview: (gallery: ImageGallery) => void
  subscribe: FolderNavigation['subscribe']
  onFail: (reason: unknown) => void
}

const encoded = (path: string) => path.split('/').map(encodeURIComponent).join('/')

// Resolve relative links in the document's directory. The native commands
// independently reject traversal and symlinks, including intermediate ones.
function relative(folder: LocalFolder, path: string, link: string) {
  if (!link) return
  try {
    if (link.startsWith('/') || link.startsWith('file:')) {
      const absolute = new URL(link, 'file:///')
      const file = decodeURIComponent(absolute.pathname)
      const prefix = folder.path.replace(/\/$/, '') + '/'
      if (absolute.hostname || !file.startsWith(prefix)) return
      return file.slice(prefix.length)
    }
    if (/^([a-z][a-z\d+.-]*:|\\)/i.test(link)) return
    const dest = new URL(link, 'qimo-file://localhost/root/' + encoded(path))
    if (!dest.pathname.startsWith('/root/')) return
    const name = decodeURIComponent(dest.pathname.slice(6))
    if (name.split('/').some((part) => !part || part.startsWith('.'))) return
    return name
  } catch {
    return
  }
}

function prepareImages(article: HTMLElement, folder: LocalFolder, path: string) {
  const images = new Map<string, HTMLImageElement[]>()
  for (const image of article.querySelectorAll<HTMLImageElement>('img[data-src]')) {
    const src = image.dataset.src!
    image.removeAttribute('data-src')
    image.loading = 'lazy'
    image.decoding = 'async'
    const file = relative(folder, path, src)
    if (file) {
      image.src = 'qimo-file://localhost/' + folder.id + '/' + encoded(file)
      if (!images.has(file)) images.set(file, [])
      images.get(file)!.push(image)
    } else if (/^data:image\/(?:png|jpeg|gif|webp|avif);base64,/i.test(src)) {
      image.src = src
    } else if (isWebAddress(src)) {
      // Browsing a local folder should never contact a tracking pixel.
      const link = document.createElement('a')
      link.dataset.href = src
      link.textContent = '网络图片 · ' + (image.alt || new URL(src).hostname)
      link.title = '在浏览器打开。导入知识库时会下载网络图片。'
      image.replaceWith(link)
    } else {
      image.replaceWith(document.createTextNode(image.alt || '无法显示图片'))
    }
  }
  return images
}

function openLink(
  props: Pick<Props, 'folder' | 'onOpen' | 'onFail'> & { file: MarkdownFile },
  link: string,
  jump: (anchor: string) => void,
  mode: OpenMode = 'current',
) {
  function openFile() {
    const path = relative(props.folder, props.file.path, link)
    if (!path) return props.onFail('无法定位当前文件夹中的链接')
    // Show an attachment in Finder without executing a file supplied by a note.
    if (!/\.md$/i.test(path)) return void revealPath(props.folder.id, path).catch(props.onFail)
    const anchor = headingOf(link)
    if (path === props.file.path && anchor) return jump(anchor)
    props.onOpen(path, anchor)
  }

  const source = currentNote.get()
  if (source && isReference(link)) {
    return void followReference(source, link, mode).catch((reason) => {
      if (localUrl.test(link)) return props.onFail(reason)
      openFile()
    })
  }
  if (localUrl.test(link)) return props.onFail('当前文档不可用')
  if (isWebAddress(link) || /^mailto:/i.test(link))
    return void invoke('open_url', { url: link }).catch(props.onFail)
  openFile()
}

function jumpToHeading(headings: HTMLElement[], anchor: string, onFail: Props['onFail']) {
  const hash = headingSlug(anchor)
  const heading = headings.find((item) => headingSlug(item.textContent || '') === hash)
  if (heading) heading.scrollIntoView()
  else onFail('未找到对应的标题')
}

function Reader({
  folder, file, outline, onInput, onOpen, onPreview, onFail, subscribe,
}: Props & { file: MarkdownFile }) {
  const article = useRef<HTMLElement>(null)
  const renderedGeneration = useRef(0)
  const [headings, setHeadings] = useState<HTMLElement[]>([])
  const [error, setError] = useState('')
  useEffect(() => {
    let active = true
    let unsubscribe: (() => void) | undefined
    void invoke<string>('render_markdown', { text: file.text })
      .then((html) => {
        if (!active || !article.current) return
        const body = article.current
        // Rust escapes raw markup and supplies inert data-src/data-href only.
        body.innerHTML = html
        // The old preview may still be visible while an external edit is rendering.
        renderedGeneration.current = file.generation
        const images = prepareImages(body, folder, file.path)
        for (const link of body.querySelectorAll('a[data-href]')) link.setAttribute('href', '#')
        const items = [...body.querySelectorAll<HTMLElement>('h1,h2,h3,h4,h5,h6')]
        setHeadings(items)
        if (file.anchor) {
          jumpToHeading(items, file.anchor, onFail)
          file.anchor = undefined
        }
        if (images.size) {
          unsubscribe = subscribe((paths) => {
            for (const name of paths.length ? paths : images.keys()) {
              for (const image of images.get(name) ?? [])
                image.src = image.src.split('?')[0] + '?v=' + Date.now()
            }
          })
        }
      })
      .catch((reason) => { if (active) setError(String(reason)) })
    return () => {
      active = false
      unsubscribe?.()
    }
  }, [file, folder, subscribe])

  function click(event: React.MouseEvent) {
    const target = event.target as HTMLElement
    if (target instanceof HTMLInputElement && target.type === 'checkbox') {
      const offset = Number(target.dataset.taskOffset)
      const generation = renderedGeneration.current
      if (!onInput({ generation, offset, checked: target.checked })) event.preventDefault()
      return
    }
    const link = target.closest('a')?.dataset.href
    if (link !== undefined) {
      event.preventDefault()
      return openLink({ folder, file, onOpen, onFail }, link, (anchor) => jumpToHeading(headings, anchor, onFail), modeFor(event))
    }
    if (target instanceof HTMLImageElement && article.current) {
      // prepareImages has already replaced external sources with links.
      // Include lazy images even if their dimensions aren't available yet.
      const nodes = [...article.current.querySelectorAll<HTMLImageElement>('img[src]')]
      const index = nodes.indexOf(target)
      if (index >= 0) onPreview({ images: nodes.map(({ src }) => ({ src })), index })
    }
  }

  return (
    <div className="writing">
      <div className="page-scroll">
        <article ref={article} className="markdown-body" onClick={click} />
        {error && <p className="empty">{error}</p>}
        {!file.text && <p className="empty">文档为空，点击「编辑」开始写作</p>}
      </div>
      {outline && !!headings.length && (
        <aside className="outline">
          <strong>大纲</strong>
          {headings.map((heading, index) => (
            <button
              key={index}
              style={{ paddingLeft: (Number(heading.tagName[1]) - 1) * 12 }}
              onClick={() => heading.scrollIntoView()}
            >
              {heading.textContent}
            </button>
          ))}
        </aside>
      )}
    </div>
  )
}

interface Projection {
  content: string
  links: Record<string, string>
}

function RichEditor({ editor, file, folder, outline, onFail, onPreview, onInput, onOpen }: Props & { file: MarkdownFile }) {
  // Keep the initial source and Lake's first normalized serialization together.
  // Autosave only updates the disk revision. It must never reset the caret or undo stack.
  const [original] = useState(() => ({
    text: file.text,
    id: folder.id,
    root: folder.path,
    path: file.path,
  }))
  const [projection, setProjection] = useState<Projection>()
  const [error, setError] = useState('')
  const page = useRef<LakePage>(null)
  const baseline = useRef<string>()
  useEffect(() => {
    let active = true
    void invoke<Projection>('edit_markdown', original)
      .then((result) => {
        if (active) setProjection(result)
      })
      .catch((reason) => {
        if (active) setError(String(reason))
      })
    return () => {
      active = false
    }
  }, [original])

  useImperativeHandle(editor, () => ({
    pendingInput: (drain) => page.current?.pendingInput(drain),
    async snapshot() {
      if (!page.current || baseline.current === undefined) throw new Error('编辑器还未就绪')
      const { content: lake } = await page.current.snapshot()
      if (lake === baseline.current) return original.text
      return invoke<string>('merge_markdown', { ...original, baseline: baseline.current, lake })
    },
  }), [original])

  if (error) return <div className="empty" role="alert">无法载入富文本，请切换到源码。{error}</div>
  if (!projection) return <div className="empty">正在打开文档…</div>
  return (
    <LakePage
      ref={page}
      folder={original}
      pageId={file.generation}
      front
      title=""
      reading={false}
      outline={outline}
      content={projection.content}
      markdownLinks={projection.links}
      onMarkdownLink={(url, mode) => {
        const link = projection.links[url]
        if (!link) return onFail('图片或链接不可用')
        openLink({ folder, file, onOpen, onFail }, link, (anchor) => page.current?.jumpToAnchor(anchor), mode)
      }}
      onReady={(value) => { baseline.current = value }}
      onTitle={() => {}}
      onChanged={onInput}
      onPreview={onPreview}
      onFail={onFail}
    />
  )
}

function SourceEditor({ file, onInput, onComposition }: Props & { file: MarkdownFile }) {
  const field = useRef<HTMLTextAreaElement>(null)
  useLayoutEffect(() => {
    const element = field.current!
    if (element.value === file.text) return
    const { selectionStart, selectionEnd, scrollTop } = element
    element.value = file.text
    element.setSelectionRange(selectionStart, selectionEnd)
    element.scrollTop = scrollTop
  }, [file.generation])
  return (
    <textarea
      aria-label="Markdown 源文"
      className="markdown-editor page-scroll"
      ref={field}
      autoFocus
      autoCorrect="off"
      autoCapitalize="off"
      spellCheck={false}
      placeholder="用 Markdown 写作，修改将自动保存到原文件"
      onCompositionStart={() => onComposition(true)}
      onCompositionEnd={(event) => {
        onInput(event.currentTarget.value)
        onComposition(false)
      }}
      onInput={(event) => onInput(event.currentTarget.value)}
    />
  )
}

export default function MarkdownPage(props: Props) {
  const { folder, file, onResolve } = props
  if (!file)
    return (
      <div className="empty local-folder">
        <FolderOpen size={38} />
        <h2>{folder.name}</h2>
        <span>从左侧选择 Markdown 文档，修改会直接保存到原文件。</span>
      </div>
    )

  return (
    <>
      {(file.conflict || file.failed) && (
        <div className="markdown-conflict" role="alert">
          <TriangleAlert size={16} />
          <span>
            {file.conflict === 'missing'
              ? '原文件已被移走或删除。'
              : file.conflict ? '其他应用已修改这个文件。' : '原文件保存失败。'}
            {file.dirty && '已暂停自动保存，草稿仍在当前页面。'}
          </span>
          <button className="small-button" onClick={() => onResolve('copy')}>另存为…</button>
          <button className="small-button" onClick={() => onResolve('discard')}>
            {file.dirty ? '放弃草稿' : '关闭文档'}
          </button>
        </div>
      )}
      {!file.editing ? (
        <Reader key={file.path} {...props} file={file} />
      ) : file.source ? (
        <SourceEditor key={file.path} {...props} file={file} />
      ) : (
        <RichEditor key={file.generation} {...props} file={file} />
      )}
    </>
  )
}

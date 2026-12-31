import React, { createRef } from 'react'
import type { Body } from '../types'
import LakePage, { type PageEvents } from './LakePage'

interface Props extends PageEvents {
  docId: number
  title: string
  body: Body
  reading: boolean
  outline: boolean
  sidePanel?: React.ReactNode
  hidden: boolean
}

interface Page {
  editor: React.RefObject<LakePage>
  id: number
  title: string
  body: Body
  used: number
  key: number
}

interface Cache {
  pages: Page[]
  active?: Page
}

export default class DocumentStage extends React.PureComponent<Props, Cache> {
  state: Cache = { pages: [] }

  // Keep at most three independent histories. Never move a cached DOM subtree:
  // doing so would invalidate WebKit's layout and disturb the selection.
  static getDerivedStateFromProps(
    { docId: id, title, body }: Props,
    { pages, active }: Cache,
  ): Cache | null {
    if (active?.id === id && active.body === body && active.title === title) return null
    const used = (active?.used ?? 0) + 1
    const next = pages.slice()
    let index = pages.findIndex((page) => page.id === id)
    let reuse: Page | undefined
    if (index !== -1) {
      const cached = pages[index]
      // An autosave is already reflected in Lake. Reopening a changed database
      // copy must create a fresh instance even if it has the same document ID.
      if (active?.id === id || cached.body.content === body.content) reuse = cached
    } else if (pages.length < 3) {
      index = pages.length
    } else {
      const oldest = pages.reduce((a, b) => (a.used < b.used ? a : b))
      index = pages.indexOf(oldest)
      if (oldest.editor.current?.canReplace(body.content)) reuse = oldest
    }
    const page = {
      id,
      title,
      body,
      used,
      key: reuse?.key ?? used,
      editor: reuse?.editor ?? createRef<LakePage>(),
    }
    next[index] = page
    return { pages: next, active: page }
  }

  private current() {
    const editor = this.state.active?.editor.current
    if (!editor) throw new Error('编辑器尚未就绪')
    return editor
  }

  cachedBody(id: number) {
    return this.state.pages.find((page) => page.id === id)?.body
  }
  focusBody() {
    this.current().focusBody()
  }
  jumpToAnchor(anchor: string) {
    this.current().jumpToAnchor(anchor)
  }
  focusTitle() {
    this.current().focusTitle()
  }
  pendingInput(drain?: boolean) {
    return this.current().pendingInput(drain)
  }
  undoMedia() {
    return this.state.pages.flatMap(({ id, editor }) => {
      const assets = editor.current?.undoMedia()
      return assets?.size ? [{ id, assets: [...assets] }] : []
    })
  }
  snapshot() {
    return this.current().snapshot()
  }
  reusable() {
    return this.current().reusable()
  }

  render() {
    const { docId, reading, outline, onTitle, onChanged, onFail, onPreview } = this.props
    return (
      <div className="doc-stack" hidden={this.props.hidden} inert={this.props.hidden ? '' : undefined}>
        {this.state.pages.map((page) => {
          const front = page.id === docId
          return (
            <div key={page.key} className="doc-layer" inert={front ? undefined : ''}>
              <LakePage
                ref={page.editor}
                pageId={page.id}
                front={front}
                title={page.title}
                content={page.body.content}
                reading={reading}
                outline={outline && front}
                sidePanel={front ? this.props.sidePanel : undefined}
                onTitle={onTitle}
                onChanged={onChanged}
                onTasksSaved={this.props.onTasksSaved}
                onFail={onFail}
                onPreview={onPreview}
              />
            </div>
          )
        })}
      </div>
    )
  }
}

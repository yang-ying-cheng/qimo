// Browser-local notes shared by the workspace navigation and shortcut tests.
export function installFixture(png) {
  const bytes = Uint8Array.from(atob(png), (c) => c.charCodeAt(0))
  window.pasteImage = () => {
    const data = new DataTransfer()
    data.items.add(new File([bytes], 'fixture.png', { type: 'image/png' }))
    const event = new ClipboardEvent('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'clipboardData', { value: data })
    document.activeElement.dispatchEvent(event)
  }
  const seed = (prefix) =>
    Array.from({ length: 6 }, (_, i) => {
      const id = i + 1
      const content =
        '<p><span>' +
        prefix +
        '正文' +
        id +
        '</span></p><h2><span>大纲' +
        id +
        '</span></h2><p><span>末尾' +
        id +
        '</span></p>'
      return { id, title: '文档' + id, content }
    })
  const persist = () => localStorage.setItem('fixtures', JSON.stringify(window.notes))
  window.notes = JSON.parse(localStorage.getItem('fixtures')) ?? seed('原始')
  window.writes = []
  window.loads = []
  window.imageWrites = 0
  window.__TAURI_INTERNALS__ = {
    async invoke(name, args = {}) {
      const note = window.notes[args.id - 1]
      switch (name) {
        case 'load_workspace': {
          const docs = window.notes.map(({ id, title }) => ({
            id,
            title,
            baseId: 1,
            parentId: null,
            hasChildren: false,
            lastOpenedAt: null,
          }))
          const activeId = args.focusId ?? 1
          return {
            docs,
            activeId,
            books: [{ id: 1, name: '切换测试' }],
            baseId: 1,
            ancestors: [docs[activeId - 1]],
          }
        }
        case 'load_document':
          window.loads.push(args.id)
          if (window.baseline) return note.content
          return {
            content: args.known === note.content ? null : note.content,
            tag: note.content,
            title: note.title,
            published: !!note.published,
            hasDraft: !note.published,
          }
        case 'publish_document':
          note.published = true
          persist()
          return
        case 'mark_opened':
          if (window.holdVisit)
            await new Promise((resolve) => {
              window.releaseVisit = resolve
            })
          return
        case 'save_document':
          if (window.rejectSave) throw Error('模拟写入失败')
          Object.assign(note, args)
          persist()
          window.writes.push(args)
          return args.content
        case 'save_image_info':
          if (!(args instanceof Uint8Array) || args.byteLength !== bytes.byteLength)
            throw Error('Invalid binary upload')
          window.imageWrites++
          await new Promise((resolve) => setTimeout(resolve, 120))
          return { id: 42, width: 512, height: 512 }
        case 'get_image_info':
          return { id: 42, width: 512, height: 512, tileHeight: null }
        case 'restore_database':
          window.notes = seed('恢复')
          persist()
          return true
        default:
          throw new Error(name)
      }
    },
  }
}

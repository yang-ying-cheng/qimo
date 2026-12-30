// Loaded only by tests/native.mjs --folders. All files are synthetic.
window.addEventListener('load', async () => {
  const ipc = (name, args) => window.__TAURI_INTERNALS__.invoke(name, args)
  const report = (message, done = false) => ipc('qa_report', { message, done })
  const find = (selector) => document.querySelector(selector)
  const wait = async (check, label) => {
    const start = Date.now()
    while (!check()) {
      if (find('.save.failed') || Date.now() - start > 12000)
        throw new Error(label + ' ' + document.body.innerText.slice(-380))
      await new Promise((resolve) => setTimeout(resolve, 40))
    }
  }
  const row = (title) => find('.folder-tree button[title="' + title + '"]')
  const button = (name, selector = 'button') =>
    [...document.querySelectorAll(selector)].find((el) => el.textContent.trim() === name)
  const lake = () => find('.lake-root .ne-engine[contenteditable=true]')
  const source = () => find('textarea.markdown-editor')
  const preview = async (text) => {
    await wait(
      () => find('.desk:not([inert]) .markdown-body')?.textContent.includes(text) &&
        button('编辑', '.topline button'),
      'read-only preview: ' + text,
    )
    if (find('.markdown-body').isContentEditable || lake() || source() || find('.topline .save'))
      throw new Error('Markdown opened in edit mode')
  }
  const switchView = async (name, ready) => {
    const control = () => button(name, '.topline button')
    await wait(() => control() && !find('.workspace[inert]'), name + ' button')
    control().click()
    await wait(ready, name)
  }
  const editEnd = async (editor, text = '最后一段') => {
    editor.focus()
    await wait(() => document.activeElement === editor, 'focus Lake')
    const nodes = document.createTreeWalker(editor, NodeFilter.SHOW_TEXT)
    let node
    while ((node = nodes.nextNode())) {
      const index = node.data.indexOf(text)
      if (index === -1) continue
      getSelection().collapse(node, index + text.length)
      // Let WebKit deliver selectionchange to Lake before the next input.
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
      if (getSelection().anchorNode !== node || getSelection().anchorOffset !== index + text.length)
        throw new Error('caret moved before input: ' + getSelection().anchorNode?.textContent)
      return
    }
    throw new Error('last paragraph missing')
  }
  try {
    await wait(() => row('子目录'), 'cold open')
    if (row('ignored.txt') || row('图 片.png')) throw new Error('non Markdown item')
    row('子目录').click()
    await wait(() => row('子目录/笔记.md'), 'expand')
    row('子目录/笔记.md').click()
    await preview('最后一段')
    const edit = new KeyboardEvent('keydown', { key: 'e', code: 'KeyE', bubbles: true, cancelable: true })
    find('.markdown-body').dispatchEvent(edit)
    if (!edit.defaultPrevented) throw new Error('E shortcut ignored in Markdown preview')
    await wait(() => lake()?.textContent.includes('最后一段'), 'E opens Lake editor')
    await wait(() => find('.lake-root img[src^="qimo-file:"]')?.naturalWidth, 'Lake local image')
    await switchView('源码', source)
    const original = source().value
    if (!original.includes('![照片](../图%20片.png "原图")')) throw new Error('relative image lost')
    await switchView('富文本', () => lake()?.textContent.includes('最后一段'))
    await switchView('完成', () => find('.markdown-body img')?.naturalWidth)
    await preview('最后一段')
    find('.markdown-body img').click()
    await wait(() => find('.image-frame.loaded'), 'image preview')
    find('.lightbox').click()
    await wait(() => !find('.lightbox'), 'close preview')
    await switchView('编辑', () => lake()?.textContent.includes('最后一段'))
    await report('unmodified')
    await wait(() => row('新增.md'), 'real-time create')

    const editor = lake()
    await editEnd(editor)
    document.execCommand('insertText', false, '原地')
    await wait(() => find('.save')?.textContent.includes('保存中'), 'Lake dirty')
    await wait(() => find('.save')?.textContent === '已保存到原文件', 'Lake autosave')
    const [folder] = await ipc('list_folders')
    const saved = await ipc('read_markdown', { id: folder.id, path: '子目录/笔记.md' })
    if (saved.text !== original.replace('最后一段', '最后一段原地'))
      throw new Error('autosave changed untouched Markdown: ' + saved.text)

    // Without restoring focus or the caret, type after the acknowledgement.
    if (lake() !== editor) throw new Error('autosave remounted Lake')
    document.execCommand('insertText', false, '编辑')
    await wait(() => editor.textContent.includes('最后一段原地编辑'), 'post-save caret')
    await switchView('源码', source)
    const edited = original.replace('最后一段', '最后一段原地编辑')
    if (source().value !== edited) throw new Error('rich to source: ' + source().value)
    source().value = edited.replace('原地编辑', '原地编辑与源码修改')
    source().dispatchEvent(new Event('input', { bubbles: true }))
    await switchView('富文本', () => lake()?.textContent.includes('最后一段原地编辑与源码修改'))
    await switchView('完成', () => find('.markdown-body')?.textContent.includes('原地编辑与源码修改'))
    await report('saved')
    await wait(() => find('.markdown-body h1')?.textContent === '外部修改', 'atomic replacement')
    await report('refreshed')
    await wait(() => !row('新增.md'), 'real-time removal')
    if ((await ipc('load_workspace')).books.length) throw new Error('implicit import')
    await report('hot')
    await wait(() => row('项目.MD'), 'second open')
    row('项目.MD').click()
    await preview('热启动')
    await switchView('编辑', () => lake()?.textContent.includes('热启动'))
    const clipboard = new DataTransfer()
    const png = await (await fetch('/screenshot.png')).blob()
    clipboard.items.add(new File([png], '截图.png', { type: 'image/png' }))
    const paste = new ClipboardEvent('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(paste, 'clipboardData', { value: clipboard })
    await editEnd(lake(), '热启动')
    lake().dispatchEvent(paste)
    await wait(() => find('.lake-root img[src*="/assets/"]')?.naturalWidth, 'pasted image')
    await switchView('源码', source)
    if (!source().value.includes('](assets/') || source().value.includes('qimo-file:'))
      throw new Error('pasted image not relative: ' + source().value)
    find('[aria-label="更多操作 临时目录"]').click()
    await wait(() => button('移除'), 'more')
    button('移除').click()
    await wait(() => button('移除文件夹'), 'confirm')
    button('移除文件夹').click()
    await wait(() => row('子目录'), 'remove')
    find('[aria-label="更多操作 本地手记"]').click()
    await wait(() => button('转为知识库'), 'menu')
    button('转为知识库').click()
    await wait(() => find('.import-dialog h3')?.textContent === '导入完成', 'import')
    if (!find('.counts')?.textContent.includes('1 张图片')) throw new Error('image not imported')
    find('.import-dialog .primary').click()
    await wait(() => find('.lake-root')?.textContent.includes('外部修改'), 'imported preview')
    await switchView('编辑', () => lake()?.textContent.includes('外部修改'))
    await wait(() => find('.lake-root img[src^="qimo:"]')?.naturalWidth, 'Lake database image')
    await report('converted', true)
  } catch (error) {
    await report('FAIL ' + error, true)
  }
})

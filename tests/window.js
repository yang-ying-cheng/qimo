// Executed only in the private build produced by native.mjs.
window.addEventListener('load', async () => {
  const ipc = (name, args) => window.__TAURI_INTERNALS__.invoke(name, args)
  const report = (message, done = false) => ipc('qa_report', { message, done })
  const find = (selector) => document.querySelector(selector)
  const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
  const wait = async (check, label) => {
    const start = performance.now()
    while (!check()) {
      if (performance.now() - start > 6000)
        throw new Error(label + ' ' + document.body.innerText.slice(-350))
      await delay(40)
    }
  }
  const assert = (ok, message) => {
    if (!ok) throw new Error(message)
  }
  const change = (field, value) => {
    field.value = value
    field.dispatchEvent(new Event('input', { bubbles: true }))
  }
  const checkShortcuts = async () => {
    // This window has a private, non-persistent WebKit profile. Exercise the real
    // menu IPC, including its rejection path, without sending OS-wide key events.
    const rejection = await ipc('sync_shortcut_menu', { bindings: { save: 'Cmd+KeyQ' } }).catch(
      String,
    )
    assert(rejection?.includes('已被占用'), '原生菜单未拒绝退出快捷键')
    const search = () => find('[data-command="search"] .shortcut')
    const key = (key, code, flags = {}) =>
      window.dispatchEvent(new KeyboardEvent('keydown', { key, code, cancelable: true, ...flags }))
    const hint = () => find('.tools kbd')?.textContent.replaceAll(' ', '')
    find('[aria-label="打开设置"]').click()
    await wait(() => find('.settings [aria-label="快捷键"]'), '没有快捷键设置入口')
    find('.settings [aria-label="快捷键"]').click()
    await wait(search, '没有搜索快捷键')
    search().click()
    await wait(() => search().classList.contains('active'), '未进入录制')
    key('Escape', 'Escape')
    await wait(() => search() && !search().classList.contains('active'), '未取消录制')
    assert(hint() === '⌘K', '取消后搜索快捷键被改动')
    search().click()
    await wait(() => search().classList.contains('active'), '无法重新录制')
    key('p', 'KeyP', { metaKey: true })
    await wait(() => hint() === '⌘P', '同步原生菜单和侧栏快捷键失败')
    find('[data-command="search"] [title="恢复默认快捷键"]').click()
    await wait(() => hint() === '⌘K', '搜索快捷键未恢复')
    find('.modal [aria-label="关闭"]').click()
    await wait(() => find('.workspace:not([inert])'), '无法退出快捷键设置')
    await report('原生菜单保留键校验、快捷键录制取消、改键与恢复已验证')
  }
  const pasteScreenshot = async () => {
    const bytes = await (await fetch('/screenshot.png')).arrayBuffer()
    const content = new DataTransfer()
    content.items.add(new File([bytes], 'screenshot.png', { type: 'image/png' }))
    assert(bytes.byteLength && content.files.length === 1, '测试截图未进入剪贴板')
    const el = find('.ne-engine[contenteditable=true]')
    el.focus()
    await wait(() => document.activeElement === el, '正文没有获得焦点')
    document.execCommand('insertText', false, '本地窗口正文')
    // Let WebKit deliver selectionchange between two distinct input events.
    await new Promise((resolve) => requestAnimationFrame(resolve))
    await wait(
      () => el.textContent.includes('本地窗口正文') && el.contains(getSelection()?.anchorNode),
      '文字输入后未定位到正文光标',
    )
    const event = new ClipboardEvent('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'clipboardData', { value: content })
    el.dispatchEvent(event)
    await wait(() => find('.lake-root img[src^="qimo:"]')?.naturalWidth > 0, '本地协议图片未显示')
    const first = await ipc('save_image_info', new Uint8Array(bytes))
    assert(first.id === 1 && first.width > 0, '同图重复写入')
    const img = new Image()
    img.src = 'qimo://localhost/preview/' + first.id
    await img.decode()
    assert(img.naturalWidth > 0, '高清预览解析失败')
    await report('图片剪贴板事件、二进制去重、展示图与预览已验证')
  }
  try {
    await wait(() => find('.workspace:not([inert])'), '启动失败')
    await wait(() => !document.hidden, '测试窗口不可见，无法测量图片懒加载')
    await report('工作区可交互')
    const initial = await ipc('load_workspace')
    if (!initial.books.length) {
      await wait(() => find('.start .primary'), '缺少首次启动入口')
      find('.start .primary').click()
      await wait(() => find('.desk:not([inert]) .ne-engine[contenteditable=true]'), '无法创建文档')
      await report('原生窗口已建库')
      await pasteScreenshot()
      await wait(() => find('.save')?.textContent.includes('已保存'), '插图后未保存')
      const docs = await ipc('search_documents', { query: '窗口正文', offset: 0 })
      assert(docs.length === 1 && docs[0].snippet.includes('窗口正文'), '正文搜索失败')
      const id = docs[0].id
      const child = await ipc('create_document', { baseId: docs[0].baseId, parentId: id })
      assert((await ipc('branch_size', { id })) === 2, '子树计数异常')
      await ipc('trash_document', { id: child })
      assert((await ipc('trash_documents', { offset: 0 })).length === 1, '回收站异常')
      await ipc('restore_document', { id: child })
      await wait(() => find('.desk:not([inert])'), '编辑器不可用')
      const savedTitle = find('input.page-title').value
      assert(await ipc('backup_database'), '未生成备份')
      await ipc('trash_document', { id: child })
      await ipc('purge_document', { id: child })
      change(find('input.page-title'), '备份后修改')
      find('[aria-label="打开设置"]').click()
      await wait(() => find('.settings .actions button:last-child'), '设置未打开')
      find('.settings .actions button:last-child').click()
      await wait(() => find('.confirm button.destructive'), '恢复未要求确认')
      find('.confirm button.destructive').click()
      await wait(
        () => find('.desk:not([inert]) input.page-title')?.value === savedTitle,
        '恢复后仍显示旧标题',
      )
      assert((await ipc('branch_size', { id })) === 2, '恢复后丢失子文档')
      await wait(() => find('.lake-root img[src^="qimo:"]')?.naturalWidth > 0, '恢复后缺图')
      await report('备份、修改、永久删除子文档、确认整库恢复和相同 ID 重新加载已验证')
      if (window.runUploadBenchmark) await window.runUploadBenchmark({ ipc, report, assert })
      else await checkShortcuts()
      change(find('input.page-title'), '临退出前保存')
      await report('created', true)
    } else {
      assert(initial.ancestors.at(-1).title === '临退出前保存', '关闭时未保存最后的修改')
      assert(initial.docs[0].hasChildren, '子文档未恢复')
      const saved = await ipc('load_document', { id: initial.activeId })
      assert(saved.content.includes('images%2F1'), '重启后缺少已保存的图片引用')
      await wait(() => find('.lake-root img[src^="qimo:"]')?.naturalWidth > 0, '重启后图片未显示')
      find('.toggle').click()
      await wait(
        () => find('h1.page-title') && find('.lake-root img[src^="qimo:"]')?.naturalWidth > 0,
        '只读模式缺图',
      )
      assert(!find('.ne-engine[contenteditable=true]'), '只读模式仍可编辑')
      assert(!find('iframe'), '意外出现 iframe')
      if (window.runBenchmark)
        await window.runBenchmark({ ipc, report, find, change, wait, assert, delay })
      await report('reopened', true)
    }
  } catch (error) {
    const picture = find('.lake-root img')
    await report(
      JSON.stringify({
        visibility: document.visibilityState,
        cards: document.querySelectorAll('.lake-root ne-card[data-card-name="image"]').length,
        source: picture?.src.slice(0, 80),
        decoded: picture?.naturalWidth,
      }),
    )
    await report('FAIL ' + String(error) + ' ' + error.stack, true)
  }
})

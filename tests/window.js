// Executed only in the private build produced by native.mjs.
window.addEventListener('load', async () => {
  const ipc = (name, args) => window.__TAURI_INTERNALS__.invoke(name, args)
  const report = (message, done = false) => ipc('qa_report', { message, done })
  const find = (selector) => document.querySelector(selector)
  const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
  const wait = async (check, label, interval = 40) => {
    const start = performance.now()
    while (!check()) {
      if (performance.now() - start > 6000)
        throw new Error(label + ' ' + document.body.innerText.slice(-350))
      await delay(interval)
    }
  }
  const assert = (ok, message) => {
    if (!ok) throw new Error(message)
  }
  const change = (field, value) => {
    field.value = value
    field.dispatchEvent(new Event('input', { bubbles: true }))
  }
  const key = (key, code, flags = {}) =>
    window.dispatchEvent(new KeyboardEvent('keydown', { key, code, cancelable: true, ...flags }))
  const savedTitle = '窗口验证'
  const lastDraft = '临退出前保存'
  const preview = async (title) => {
    await wait(
      () =>
        find('.desk:not([inert]) .toggle')?.textContent === '编辑' &&
        find('h1.page-title')?.textContent === title &&
        find('.lake-root img[src^="qimo:"]')?.naturalWidth > 0,
      '预览模式下标题或图片未显示',
    )
    assert(!find('.save') && !find('.ne-engine[contenteditable=true]'), '预览模式仍可编辑')
    assert(find('.topline [aria-label="文档信息"]') && find('.topline [aria-label="更多"]'), '缺少文档操作')
  }
  const edit = async () => {
    assert(!key('e', 'KeyE'), '预览模式下未响应 E')
    await wait(
      () =>
        find('.desk:not([inert]) .toggle')?.textContent === '更新' &&
        find('input.page-title') &&
        find('.ne-engine[contenteditable=true]'),
      '未进入更新文档模式',
    )
  }
  const publish = async (title) => {
    assert(!key('r', 'KeyR', { metaKey: true }), '未拦截 ⌘R')
    await preview(title)
  }
  const openDocumentExport = async () => {
    find('.topline [aria-label="更多"]').click()
    const trigger = () => find('.doc-more .doc-commands button[aria-expanded]')
    await wait(trigger, '更多面板未在正文右侧打开')
    trigger().click()
    await wait(() => find('.doc-formats')?.textContent.includes('PDF 格式'), '导出子项未原地展开')
    assert(find('.doc-formats').textContent.includes('MD 格式'), '缺少 Markdown 导出')
    return Array.from(document.querySelectorAll('.doc-formats button'))
  }
  const checkDocumentPanels = async () => {
    const editor = find('.lake-root').firstElementChild
    const info = () => find('.writing > aside.doc-side.doc-info[aria-label="文档信息"]')
    const more = () => find('.writing > aside.doc-side.doc-more[aria-label="文档操作"]')
    const outline = () => find('.writing > .outline')
    find('.topline [aria-label="文档信息"]').click()
    await wait(() => info()?.textContent.includes('1 张'), '信息面板图片统计异常')
    assert(!outline() && !more(), '文档信息未替换大纲')
    find('.lake-root').click()
    await openDocumentExport()
    assert(more() && !outline() && !info(), '更多和信息面板重叠')
    key('Escape', 'Escape')
    await wait(outline, '关闭更多后未恢复大纲')
    assert(!more() && editor && editor === find('.lake-root').firstElementChild, '切换面板重建了文档')
    await report('右侧文档信息、更多、导出选项和返回大纲已验证')
  }
  const checkShortcuts = async () => {
    // This window has a private, non-persistent WebKit profile. Exercise the real
    // menu IPC, including its rejection path, without sending OS-wide key events.
    const rejection = await ipc('sync_shortcut_menu', { bindings: { save: 'Cmd+KeyQ' } }).catch(
      String,
    )
    assert(rejection?.includes('已被占用'), '原生菜单未拒绝退出快捷键')
    const search = () => find('[data-command="search"] .shortcut')
    const hint = () => find('.tools kbd')?.textContent.replaceAll(' ', '')
    find('[aria-label="打开设置"]').click()
    await wait(() => find('.settings [aria-label="快捷键"]'), '没有快捷键设置入口')
    const version = await ipc('current_version')
    assert(find('.update-version strong')?.textContent === '当前版本 ' + version, '设置和应用版本不一致')
    assert(find('.update-settings input')?.checked === false, '启动时不应默认联网检查更新')
    await report('设置页版本及更新默认值已验证')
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
  const checkBook = async () => {
    const editor = find('.lake-root')
    find('.library-home').click()
    await wait(() => find('.book-stats')?.textContent.includes('1 篇文档'), '知识库统计异常')
    assert(find('.catalog time')?.textContent, '没有文档更新时间')
    assert(find('.home-icon [data-initial]'), '未显示知识库首字符')
    find('.home-icon').click()
    await wait(() => find('.book-icon-dialog input'), '未打开知识库图标设置')
    const image = await (await fetch('/screenshot.png')).blob()
    const data = new DataTransfer()
    data.items.add(new File([image], 'icon.png', { type: 'image/png' }))
    const input = find('.book-icon-dialog input')
    input.files = data.files
    input.dispatchEvent(new Event('change', { bubbles: true }))
    await wait(() => find('.book-icon-dialog img')?.naturalWidth === 128, '图标预览异常')
    find('.book-icon-dialog .primary').click()
    await wait(() => !find('.book-icon-dialog') || find('.book-icon-dialog [role=alert]'), '保存超时')
    assert(!find('.book-icon-dialog'), find('.book-icon-dialog [role=alert]')?.textContent)
    const state = await ipc('load_workspace')
    assert(state.books[0].hasIcon, '工作区未记录图标')
    const png = await ipc('get_book_icon', { baseId: state.baseId })
    assert(png?.length > 0, '图标读取为空')
    await wait(() => find('.home-icon img')?.naturalWidth === 128, '未显示已保存的图标')
    find('.doc-tab').click()
    await preview(savedTitle)
    assert(find('.lake-root') === editor, '返回文档时编辑器重载')
    await report('原生知识库首页、图标写入和返回编辑器已验证')
  }
  const cancelExport = async (trigger) => {
    // React promptly to the first progress event even on a small, one-page PDF.
    await wait(() => find('.export-dialog progress') && find(trigger), '没有收到原生进度事件', 5)
    assert(!find('.notice'), '导出进度仍在底部显示')
    find(trigger).click()
    const stop = () => find('.export-dialog button.primary.destructive')
    await wait(() => stop()?.textContent === '停止导出', '停止导出未要求确认', 5)
    stop().click()
    await wait(
      () => !find('.export-dialog') && find('.notice')?.textContent.includes('导出已取消'),
      '未取消实际导出进程',
    )
  }
  const checkExport = async () => {
    const formats = await openDocumentExport()
    formats.find((button) => button.textContent === 'PDF 格式').click()
    await cancelExport('.export-dialog [aria-label="关闭导出"]')
    const retry = await openDocumentExport()
    retry.find((button) => button.textContent === 'MD 格式').click()
    await wait(
      () => !find('.export-dialog') && find('.notice')?.textContent.includes('文档已导出'),
      '取消后无法导出 Markdown 文档',
    )
    await report('单篇 PDF 进度、关闭确认、取消后重新导出 Markdown 已验证')

    find('.book-shelf.compact .compact-toggle')?.click()
    await wait(() => find('.book-shelf:not(.compact)'), '无法展开知识库栏')
    async function start(label) {
      find('.shelf-more').click()
      await wait(() => find('.shelf-export > button'), '未显示导出菜单')
      find('.shelf-export > button').click()
      await wait(() => find('.export-options'), '未显示导出格式')
      const options = Array.from(document.querySelectorAll('.export-options button'))
      options.find((button) => button.textContent === label).click()
      await wait(() => find('.export-dialog .primary:not(:disabled)'), '未显示导出设置')
      find('.export-dialog .primary').click()
    }
    await start('导出为 PDF')
    await cancelExport('.export-dialog footer button')
    await start('导出为压缩包')
    await wait(() => find('.export-dialog .source')?.textContent.endsWith('.zip'), '未生成压缩包')
    assert(find('.export-dialog .counts').textContent.includes('1 张图片'), '导出原图计数错误')
    await wait(() => find('.export-dialog .primary:not(:disabled)'), '无法关闭导出结果')
    find('.export-dialog .primary').click()
    await wait(() => !find('.export-dialog'), '关闭导出结果失败')
    await report('原生 PDF 取消、ZIP 导出和图片计数已验证')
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
  const checkImageTools = async () => {
    find('.lake-root img.ne-image').click()
    await wait(() => find('.image-toolbar'), '未打开图片工具栏')
    find('.image-toolbar [aria-label="旋转图片"]').click()
    await wait(() => find('.save')?.textContent.includes('草稿保存中'), '未触发图片自动保存')
    await wait(() => find('.save')?.textContent === '草稿已保存', '旋转图片未保存')
    const { activeId } = await ipc('load_workspace')
    const saved = await ipc('load_document', { id: activeId, draft: true })
    assert(decodeURIComponent(saved.content).includes('"rotation":90'), '图片旋转没有写入笔记')
    const sample = document.createElement('canvas')
    sample.width = 880
    sample.height = 160
    const ctx = sample.getContext('2d')
    ctx.fillStyle = 'white'
    ctx.fillRect(0, 0, sample.width, sample.height)
    ctx.fillStyle = 'black'
    ctx.font = '64px sans-serif'
    ctx.fillText('图片文字 TEXT 1200', 50, 105)
    const blob = await new Promise((resolve) => sample.toBlob(resolve))
    const { id } = await ipc('save_image_info', new Uint8Array(await blob.arrayBuffer()))
    const text = await ipc('recognize_image_text', { id })
    assert(text.includes('1200'), '本地文字识别失败 ' + text)
    await report('图片工具栏旋转、保存和 macOS 本地文字识别已验证')
    const note = find('.lake-root')
    assert(
      await ipc('open_page', { url: 'file:///tmp' }).then(
        () => false,
        () => true,
      ),
      '禁止本地文件导航',
    )
    await ipc('open_page', { url: 'https://example.invalid/image-link' })
    for (let i = 0; i < 100 && (await ipc('qa_page')) === ''; i++) await delay(40)
    assert((await ipc('qa_page')) === 'private', '独立网页视图未正确加载')
    await ipc('close_page')
    assert((await ipc('qa_page')) === null && note === find('.lake-root'), '返回笔记时编辑器已重载')
    await report('当前页面打开、网页隔离和返回笔记已验证')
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
      assert(find('.toggle')?.textContent === '发布', '新文档未显示发布按钮')
      assert(find('.book-shelf.compact') && find('.tree'), '打开文档后未单独折叠知识库栏')
      change(find('input.page-title'), savedTitle)
      await pasteScreenshot()
      await wait(() => find('.save')?.textContent === '草稿已保存', '插图后未保存草稿')
      const { activeId } = await ipc('load_workspace')
      const draft = await ipc('load_document', { id: activeId, draft: true })
      assert(!draft.published && draft.hasDraft && draft.title === savedTitle, '自动保存意外发布')
      if (!window.runUploadBenchmark) await checkImageTools()
      await publish(savedTitle)
      const published = await ipc('load_document', { id: activeId })
      assert(published.published && !published.hasDraft, '发布后仍存在草稿')
      await report('新建文档、草稿自动保存与 ⌘R 首次发布已验证')
      if (!window.runUploadBenchmark) {
        await checkDocumentPanels()
        await checkBook()
        await checkExport()
      }
      const docs = await ipc('search_documents', { query: '窗口正文', offset: 0 })
      assert(docs.length === 1 && docs[0].snippet.includes('窗口正文'), '正文搜索失败')
      const id = docs[0].id
      const child = await ipc('create_document', { baseId: docs[0].baseId, parentId: id })
      assert((await ipc('branch_size', { id })) === 2, '子树计数异常')
      await ipc('trash_document', { id: child })
      assert((await ipc('trash_documents', { offset: 0 })).length === 1, '回收站异常')
      await ipc('restore_document', { id: child })
      if (!window.runUploadBenchmark) {
        const chunk = (offset, bytes) => window.__TAURI_INTERNALS__.invoke(
          'upload_attachment', new Uint8Array(bytes), {
            headers: {
              'x-qimo-upload': 'native-test',
              'x-qimo-size': '4',
              'x-qimo-offset': String(offset),
              'x-qimo-name': encodeURIComponent('隔离附件 #1.txt'),
            },
          },
        )
        assert(await chunk(0, [1, 2]) === null, '附件未完成就返回链接')
        const url = new URL(await chunk(2, [3, 4]))
        assert(url.searchParams.get('name') === '隔离附件 #1.txt', '附件文件名不一致')
        const content = '<p><a href="' + url.href + '">本地附件</a></p>'
        await ipc('save_document', { id: child, title: '草稿', content, plainText: '本地附件' })
        // Only the standalone OCR sample from checkImageTools has no reference.
        assert(await ipc('cleanup_unused_media') === 1, '清理应仅删除未引用的 OCR 测试图片')
        await report('分块写入、附件名称和草稿保护已验证')
      }
      await wait(() => find('.desk:not([inert])'), '编辑器不可用')
      assert(await ipc('backup_database'), '未生成备份')
      if (!window.runUploadBenchmark)
        await ipc('set_book_icon', { baseId: docs[0].baseId, png: null })
      await ipc('trash_document', { id: child })
      await ipc('purge_document', { id: child })
      if (!window.runUploadBenchmark) {
        assert(await ipc('cleanup_unused_media') === 0, '彻底删除后有未清理的资源')
      }
      await edit()
      change(find('input.page-title'), '备份后修改')
      // Publish immediately, before the autosave timer can run.
      await publish('备份后修改')
      assert((await ipc('load_document', { id })).title === '备份后修改', '更新遗漏最新修改')
      find('[aria-label="打开设置"]').click()
      await wait(() => find('.settings .actions button:last-child'), '设置未打开')
      find('.settings .actions button:last-child').click()
      await wait(() => find('.confirm button.destructive'), '恢复未要求确认')
      find('.confirm button.destructive').click()
      await preview(savedTitle)
      assert((await ipc('branch_size', { id })) === 2, '恢复后丢失子文档')
      await report('备份、修改、永久删除子文档、确认整库恢复和相同 ID 重新加载已验证')
      if (window.runScrollBenchmark) await window.seedBenchmark({ ipc, report, assert })
      else if (window.runUploadBenchmark) await window.runUploadBenchmark({ ipc, report, assert })
      else await checkShortcuts()
      await edit()
      change(find('input.page-title'), lastDraft)
      await report('created', true)
    } else {
      assert(initial.ancestors.at(-1).title === savedTitle, '关闭时意外发布草稿')
      await preview(savedTitle)
      assert(find('.book-shelf.compact'), '重新打开文档时未折叠知识库栏')
      assert(initial.docs[0].hasChildren, '子文档未恢复')
      if (!window.runUploadBenchmark) {
        assert(initial.books[0].hasIcon, '备份恢复后丢失知识库图标')
        await wait(() => find('.tree-heading img')?.naturalWidth === 128, '重启后图标未显示')
        await report('知识库图标随备份恢复和重启后读取已验证')
      }
      const saved = await ipc('load_document', { id: initial.activeId })
      assert(saved.published && saved.hasDraft && saved.title === savedTitle, '发布与草稿状态异常')
      assert(saved.content.includes('images%2F1'), '重启后缺少已保存的图片引用')
      await edit()
      assert(find('input.page-title').value === lastDraft, '未恢复关闭时的最后一次修改')
      find('.toggle').click()
      await preview(lastDraft)
      const updated = await ipc('load_document', { id: initial.activeId })
      assert(updated.title === lastDraft && !updated.hasDraft, '更新后发布内容或草稿状态异常')
      await report('重启默认预览、E 继续草稿与更新已验证')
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

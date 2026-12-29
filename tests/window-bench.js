// Synthetic data exist only in the disposable app used by tests/native.mjs.
// Measure the raw upload in the first process, separately from search and switching.
window.runUploadBenchmark = async ({ ipc, report, assert }) => {
  const canvas = document.createElement('canvas')
  canvas.width = 3072
  canvas.height = 3072
  const pen = canvas.getContext('2d')
  const image = pen.createImageData(canvas.width, canvas.height)
  let value = 1
  for (let i = 0; i < image.data.length; i += 4) {
    value ^= value << 13
    value ^= value >>> 17
    value ^= value << 5
    image.data[i] = value & 255
    image.data[i + 1] = (value >>> 8) & 255
    image.data[i + 2] = (value >>> 16) & 255
    image.data[i + 3] = 255
  }
  pen.putImageData(image, 0, 0)
  const blob = await new Promise((resolve) => canvas.toBlob(resolve))
  const bytes = new Uint8Array(await blob.arrayBuffer())
  await report('大图上传前 ' + bytes.length + ' 字节')
  const start = performance.now()
  const info = await ipc('save_image_info', bytes)
  const elapsed = performance.now() - start
  assert(info.width === canvas.width && info.height === canvas.height, '大图尺寸不匹配')
  await report('大图上传完成 ms ' + Math.round(elapsed))
  const duplicate = await ipc('save_image_info', bytes)
  assert(duplicate.id === info.id, '大图未去重')
}

window.runBenchmark = async ({ ipc, report, find, change, wait, assert, delay }) => {
  const frame = () => new Promise((resolve) => requestAnimationFrame(resolve))
  const waitFrame = async (check, label) => {
    const start = performance.now()
    while (!check()) {
      if (performance.now() - start > 8000)
        throw new Error(label + ' ' + document.body.innerText.slice(-260))
      await frame()
    }
    return performance.now() - start
  }
  const stats = (values) => {
    const sorted = values.slice().sort((a, b) => a - b)
    const percentile = (p) => Math.round(sorted[Math.ceil(p * sorted.length) - 1])
    return { n: values.length, p50: percentile(0.5), p95: percentile(0.95) }
  }
  const loaded = await ipc('load_document', { id: 1 })
  const seed = typeof loaded === 'string' ? loaded : loaded.content
  const card = seed.match(/<card .*?<\/card>/)[0]
  assert(card.includes('images%2F1'), 'missing image seed')
  const baseId = await ipc('create_book', { name: '压测资料库' })
  const create = async (title, content) => {
    const id = await ipc('create_document', { baseId, parentId: null })
    await ipc('save_document', { id, title, content, plainText: title })
    return id
  }
  const ordinary = Array.from(
    { length: 200 },
    (_, i) => '<p><span>第' + i + '段 ' + '笔记正文内容'.repeat(25) + '</span></p>',
  ).join('')
  const a = '性能验证甲'
  const b = '性能验证乙'
  const c = '性能验证长文'
  await create(a, ordinary)
  await create(b, ordinary)
  const canvas = document.createElement('canvas')
  canvas.width = 1200
  canvas.height = 800
  const pen = canvas.getContext('2d')
  const cards = []
  for (let i = 0; i < 200; i++) {
    pen.fillStyle = '#f3f5f6'
    pen.fillRect(0, 0, 1200, 800)
    pen.fillStyle = '#183d34'
    pen.font = 'bold 48px -apple-system'
    pen.fillText('第 ' + (i + 1) + ' 篇图文摘要', 80, 120)
    for (let y = 190; y < 750; y += 45) pen.fillRect(80, y, 800 + ((i * y) % 230), 8)
    const blob = await new Promise((resolve) => canvas.toBlob(resolve))
    const { id } = await ipc('save_image_info', new Uint8Array(await blob.arrayBuffer()))
    const image = card
      .replace('images%2F1', 'images%2F' + id)
      .replace(/%22id%22%3A%22[^%]+%22/, '%22id%22%3A%22photo' + i + '%22')
    cards.push('<h2 id="head' + i + '"><span>第 ' + i + ' 节</span></h2><p>' + image + '</p>')
  }
  await create(c, cards.join(''))
  await ipc('qa_fill', { baseId })
  const library = await ipc('load_workspace', { baseId })
  assert(library.docs.length === 80, 'directory is unbounded')
  await report(
    '10 万篇目录，普通文档 ' + new Blob([ordinary]).size + ' 字节，200 张 1200×800 不同 PNG 已生成',
  )
  find('.tools button').click()
  await wait(() => find('.modal input'), 'open search')
  change(find('.modal input'), a)
  await wait(() => find('.modal .entry'), 'search target')
  find('.modal .entry').click()
  const current = (selector) =>
    (find('.doc-layer:not([inert])') ?? find('.desk'))?.querySelector(selector)
  const ready = (title) =>
    find('.desk:not([inert])') &&
    current('input.page-title')?.value === title &&
    current('.ne-engine[contenteditable=true]')
  await wait(() => ready(a), 'initial editor')
  const switchTo = async (title) => {
    const button = find('.tree .document[title="' + title + '"]')
    assert(button, 'missing row ' + title)
    // Keep a separate timestamp for actual keyboard focus and for the first frame.
    let focused
    const onFocus = (event) => {
      if (event.target.matches('.ne-engine[contenteditable=true]') && ready(title))
        queueMicrotask(() => {
          if (ready(title) && document.activeElement === event.target) focused = performance.now()
        })
    }
    document.addEventListener('focusin', onFocus)
    const start = performance.now()
    button.click()
    await waitFrame(() => ready(title), 'switch ' + title)
    document.removeEventListener('focusin', onFocus)
    assert(
      current('.lake-root').textContent.includes(title === c ? '第 0 节' : '第0段'),
      '未显示首段',
    )
    const text = performance.now() - start
    if (title === c)
      await waitFrame(() => current('.lake-root img[src^="qimo:"]')?.naturalWidth > 0, 'photo')
    return [text, performance.now() - start, focused === undefined ? null : focused - start]
  }
  const directory = []
  const ordinaryMs = []
  const focusMs = []
  const photoFocusMs = []
  const textMs = []
  const photoMs = []
  for (let i = 0; i < 30; i++) {
    const start = performance.now()
    find('.tree .arrow').click()
    await waitFrame(() => find('.tree .document[title="备忘录 1"]'), 'first child')
    directory.push(performance.now() - start)
    assert(document.querySelectorAll('.tree .row').length < 50, 'virtual tree overflow')
    find('.tree .arrow').click()
    await frame()
  }
  await report('展开万条子节点 ms ' + JSON.stringify(stats(directory)))
  for (let i = 0; i < 30; i++) {
    const [elapsed, , focus] = await switchTo(i % 2 ? a : b)
    ordinaryMs.push(elapsed)
    if (focus !== null) focusMs.push(focus)
  }
  await report('普通文档获得输入焦点 ms ' + JSON.stringify(stats(focusMs)))
  await report('普通文档点击至可输入 ms ' + JSON.stringify(stats(ordinaryMs)))
  const cold = await switchTo(c)
  await delay(1000)
  await report('200 图首次文字、首张图 ms ' + JSON.stringify(cold))
  for (let i = 0; i < 30; i++) {
    await switchTo(i % 2 ? a : b)
    const [text, photo, focus] = await switchTo(c)
    if (focus !== null) photoFocusMs.push(focus)
    textMs.push(text)
    photoMs.push(photo)
  }
  await report('200 图获得输入焦点 ms ' + JSON.stringify(stats(photoFocusMs)))
  await report('200 图预热文字、首张图 ms ' + JSON.stringify([stats(textMs), stats(photoMs)]))
  for (let i = 0; i < 10; i++) await switchTo(i % 2 ? c : a)
  assert(!find('.notice'), '编辑器报错 ' + find('.notice')?.textContent)
  await report('切换 100 次完成')

  // Repeat visits and first opens exercise different paths. Keep the original
  // 100 switches untouched, then visit 30 previously unopened documents.
  const unseen = library.docs.slice(3, 33)
  for (const doc of unseen) {
    const marker = '独立正文' + doc.id
    await ipc('save_document', {
      id: doc.id,
      title: doc.title,
      content: ordinary.replace('第0段', '第0段 ' + marker),
      plainText: marker,
    })
  }
  const firstOpen = []
  for (const [index, doc] of unseen.entries()) {
    const selector = '.tree .document[title="' + doc.title + '"]'
    find('.tree').scrollTop = Math.max(0, index - 4) * 32
    await waitFrame(() => find(selector), 'scroll to ' + doc.title)
    firstOpen.push((await switchTo(doc.title))[0])
    assert(current('.lake-root').textContent.includes('独立正文' + doc.id), '显示了另一篇文档')
  }
  await report('首次打开不同文档 ms ' + JSON.stringify(stats(firstOpen)))

  find('.tools button').click()
  await wait(() => find('.modal input'), 'open search')
  const queryTimes = []
  const resultsOnScreen = []
  for (let i = 0; i < 30; i++) {
    const query = '备忘录 ' + (91431 + i * 71)
    const start = performance.now()
    change(find('.modal input'), query)
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        watcher.disconnect()
        reject(new Error('找不到 ' + query))
      }, 8000)
      const watcher = new MutationObserver(() => {
        if (!find('.modal .entry')?.textContent.includes(query)) return
        clearTimeout(timer)
        watcher.disconnect()
        resolve()
      })
      watcher.observe(find('.modal .list'), { subtree: true, childList: true, characterData: true })
    })
    queryTimes.push(performance.now() - start)
    await frame()
    resultsOnScreen.push(performance.now() - start)
  }
  await report(
    '输入至匹配标题进入列表、下一帧 ms ' +
      JSON.stringify([stats(queryTimes), stats(resultsOnScreen)]),
  )
  find('.modal header button').click()
  await delay(5000)
  await report('搜索关闭后静置 5 秒')
}

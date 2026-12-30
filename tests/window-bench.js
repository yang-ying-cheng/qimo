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

// Build the scroll fixture before restarting. The measured viewer never shares
// a WebKit heap or decoded-image cache with the PNG generator.
const benchmarkTitles = ['性能验证甲', '性能验证乙', '性能验证长文']
window.seedBenchmark = async ({ ipc, report, assert }) => {
  const loaded = await ipc('load_document', { id: 1 })
  const seed = typeof loaded === 'string' ? loaded : loaded.content
  let card = seed.match(/<card .*?<\/card>/)[0]
  assert(card.includes('images%2F1'), 'missing image seed')
  const scale = window.scrollImageScale || 1
  // The pasted seed is a small square. Reserve the actual screenshot aspect
  // ratio for the scroll run, leaving historical switching fixtures unchanged.
  if (window.runScrollBenchmark) {
    card = card.replace(/value="data:([^"]+)"/, (_, encoded) => {
      const value = JSON.parse(decodeURIComponent(encoded))
      value.originWidth = 1200 * scale
      value.originHeight = 800 * scale
      value.width = 1200
      value.height = 800
      value.ratio = scale
      return 'value="data:' + encodeURIComponent(JSON.stringify(value)) + '"'
    })
  }
  const baseId = await ipc('create_book', { name: '压测资料库' })
  const create = async (title, content) => {
    const id = await ipc('create_document', { baseId, parentId: null })
    await ipc('save_document', { id, title, content, plainText: title })
    await ipc('publish_document', { id })
    return id
  }
  const ordinary = Array.from(
    { length: 200 },
    (_, i) => '<p><span>第' + i + '段 ' + '笔记正文内容'.repeat(25) + '</span></p>',
  ).join('')
  const [a, b, c] = benchmarkTitles
  await create(a, ordinary)
  await create(b, ordinary)
  const canvas = document.createElement('canvas')
  canvas.width = 1200 * scale
  canvas.height = 800 * scale
  const pen = canvas.getContext('2d')
  pen.scale(scale, scale)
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
    `10 万篇目录，普通文档 ${new Blob([ordinary]).size} 字节，200 张 ${canvas.width}×${canvas.height} 不同 PNG 已生成`,
  )
  return { library, ordinary }
}

window.runBenchmark = async ({ ipc, report, find, change, wait, assert, delay }) => {
  const frame = () => new Promise((resolve) => requestAnimationFrame(resolve))
  const waitFrame = async (check, label) => {
    const start = performance.now()
    while (!check()) {
      if (performance.now() - start > (window.runScrollBenchmark ? 30000 : 8000))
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
  const [a, b, c] = benchmarkTitles
  const fixture = window.runScrollBenchmark
    ? null
    : await window.seedBenchmark({ ipc, report, assert })
  find('.tools button').click()
  await wait(() => find('.modal input'), 'open search')
  change(find('.modal input'), a)
  await wait(() => find('.modal .entry'), 'search target')
  find('.modal .entry').click()
  const current = (selector) =>
    (find('.doc-layer:not([inert])') ?? find('.desk'))?.querySelector(selector)
  const ready = (title) =>
    find('.desk:not([inert]) .toggle')?.textContent === '编辑' &&
    current('h1.page-title')?.textContent === title &&
    current('.lake-root')?.textContent.includes(title === c ? '第 0 节' : '第0段')
  await wait(() => ready(a), 'initial preview')
  const switchTo = async (title) => {
    const button = find('.tree .document[title="' + title + '"]')
    assert(button, 'missing row ' + title)
    const start = performance.now()
    button.click()
    await waitFrame(() => ready(title), 'switch ' + title)
    assert(!current('.ne-engine[contenteditable=true]'), '打开文档时意外进入编辑')
    const text = performance.now() - start
    if (title === c)
      await waitFrame(() => current('.lake-root img[src^="qimo:"]')?.naturalWidth > 0, 'photo')
    return [text, performance.now() - start]
  }
  if (window.runScrollBenchmark) {
    await switchTo(c)
    return window.runScrollBenchmark({ current, find, frame, waitFrame, stats, assert, report, delay })
  }
  const { library, ordinary } = fixture
  const directory = []
  const ordinaryMs = []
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
    const [elapsed] = await switchTo(i % 2 ? a : b)
    ordinaryMs.push(elapsed)
  }
  await report('普通文档点击至预览首帧 ms ' + JSON.stringify(stats(ordinaryMs)))
  const cold = await switchTo(c)
  await delay(1000)
  await report('200 图首次文字、首张图 ms ' + JSON.stringify(cold))
  for (let i = 0; i < 30; i++) {
    await switchTo(i % 2 ? a : b)
    const [text, photo] = await switchTo(c)
    textMs.push(text)
    photoMs.push(photo)
  }
  await report('200 图预热文字、首张图 ms ' + JSON.stringify([stats(textMs), stats(photoMs)]))
  for (let i = 0; i < 10; i++) await switchTo(i % 2 ? c : a)
  assert(!find('.notice'), '编辑器报错 ' + find('.notice')?.textContent)
  await report('切换 100 次完成')

  // Editing now starts from the preview. Measure it separately so creation
  // of a writable Lake instance does not distort the navigation benchmark.
  for (const title of [c, a]) {
    if (!ready(title)) await switchTo(title)
    const start = performance.now()
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'e', code: 'KeyE', cancelable: true }))
    await waitFrame(
      () =>
        current('input.page-title')?.value === title &&
        current('.ne-engine[contenteditable=true]') === document.activeElement,
      'edit ' + title,
    )
    await report(title + ' E 至获得输入焦点首帧 ms ' + Math.round(performance.now() - start))
    assert(find('.toggle')?.textContent === '更新', '编辑已发布文档时未显示更新')
    find('.toggle').click()
    await waitFrame(() => ready(title), 'return to preview ' + title)
  }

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
    await ipc('publish_document', { id: doc.id })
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

  // This additional sample comes after the unchanged before/after workload.
  if (!find('[aria-label="专注模式"]')) return
  const mounted = document.querySelectorAll('.doc-layer').length
  const tree = find('.tree')
  const start = performance.now()
  const visited = new Set([unseen.at(-1).title])
  for (let step = 0; step < 20 && visited.size < 100; step++) {
    tree.scrollTop = step * 32 * 10
    await frame()
    await frame()
    for (const row of tree.querySelectorAll('.document[title]')) {
      if (!visited.has(row.title)) {
        visited.add(row.title)
        row.dispatchEvent(new MouseEvent('auxclick', { button: 1, bubbles: true }))
      }
      if (visited.size === 100) break
    }
  }
  await waitFrame(() => document.querySelectorAll('.tab-strip [role=tab]').length === 100, '100 background tabs')
  assert(document.querySelectorAll('.doc-layer').length === mounted && mounted <= 3, '后台标签加载了正文')
  await report('后台打开至 100 个标签 ms ' + Math.round(performance.now() - start))
  await delay(5000)
  await report('100 个标签静置 5 秒，挂载文档 ' + mounted)
}

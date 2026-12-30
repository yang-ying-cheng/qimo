// Native WKWebView only. Use the same distance and speed across refresh rates.
window.runScrollBenchmark = async (helpers) => {
  const { current, find, frame, waitFrame, stats, assert, report, delay } = helpers
  await waitFrame(() => current('h1.page-title'), '未进入阅读模式')
  if (!current('.outline')) find('[aria-label="切换大纲"]').click()
  await waitFrame(
    () => current('.outline')?.querySelectorAll('button').length === 200,
    '多图大纲不完整',
  )
  const scroller = current('.page-scroll')
  const root = current('.lake-root')
  assert(!root.querySelector('[contenteditable=true].ne-engine'), '仍在编辑模式')

  // Only inspect card geometry after the burst. Reading all 200 rectangles on
  // each animation frame would itself force layout during scrolling.
  async function visibleImages() {
    let images
    await waitFrame(() => {
      const view = scroller.getBoundingClientRect()
      images = Array.from(root.querySelectorAll('ne-card[data-card-name="image"]'))
        .filter((card) => {
          const box = card.getBoundingClientRect()
          return Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top) > 8
        })
        .map((card) => card.querySelector('img[src^="qimo:"]'))
      return images.length && images.every((image) => image?.naturalWidth > 0)
    }, '停下后可见图片未加载')
    await Promise.all(images.map((image) => image.decode()))
    return images
  }

  await visibleImages()
  await delay(1200)
  const duration = 2000
  const distance = 72000
  assert(scroller.scrollHeight - scroller.clientHeight >= distance, '长文档滚动区不足')
  const height = scroller.scrollHeight
  await report('阅读滚动前 ' + JSON.stringify({ height, distance, duration }))

  for (const direction of ['下行', '上行']) {
    const intervals = []
    const samples = []
    let moved = 0
    await frame()
    let last = performance.now()
    const start = last
    for (;;) {
      const fraction = Math.min(1, (last - start) / duration)
      const target = Math.round(distance * (direction === '下行' ? fraction : 1 - fraction))
      const from = scroller.scrollTop
      scroller.scrollTop = target
      await frame()
      const now = performance.now()
      intervals.push(now - last)
      last = now
      if (Math.abs(scroller.scrollTop - from) > 1) moved++
      if (fraction >= (samples.length + 1) / 4)
        samples.push(report('阅读' + direction + (samples.length + 1) * 25 + '%'))
      if (fraction === 1) break
    }
    assert(moved >= 0.95 * intervals.length && !document.hidden, '滚动距离不足或窗口已隐藏')
    assert(scroller.scrollTop === (direction === '下行' ? distance : 0), '未到滚动终点')
    const images = await visibleImages()
    const decoded = Math.round(performance.now() - last)
    await waitFrame(
      () => images.every((image) => Number(getComputedStyle(image).opacity) >= 0.99),
      '图片尚未显示',
    )
    await frame()
    const result = {
      ...stats(intervals),
      max: Math.round(Math.max(...intervals)),
      over25: intervals.filter((ms) => ms > 25).length,
      over50: intervals.filter((ms) => ms > 50).length,
      elapsed: Math.round(last - start),
      decoded,
      settled: Math.round(performance.now() - last),
      moved,
      top: scroller.scrollTop,
      visible: images.length,
      requested: root.querySelectorAll('img[src^="qimo:"]').length,
      height: scroller.scrollHeight,
    }
    await Promise.all(samples)
    await report('阅读' + direction + ' ms ' + JSON.stringify(result))
    await delay(500)
  }
  await delay(4500)
  await report('阅读滚动结束静置 5 秒')
}

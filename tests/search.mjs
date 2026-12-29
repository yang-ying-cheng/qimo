// Search interaction only. A fixed 1 ms mock replaces SQLite and IPC in both builds.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

const baseline = process.env.QIMO_BASELINE_DIST
const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
const errors = []
page.setDefaultTimeout(4500)
page.on('pageerror', (error) => errors.push(error.message))

function fixture(legacy) {
  const doc = (id) => ({ id, baseId: 1, title: '笔记' + id, parentId: null, hasChildren: false })
  window.queries = []
  window.__TAURI_INTERNALS__ = {
    async invoke(name, { focusId, query, offset } = {}) {
      if (name === 'load_workspace')
        return {
          baseId: 1,
          books: [{ id: 1, name: '本地库' }],
          docs: [],
          activeId: focusId,
          ancestors: focusId ? [doc(focusId)] : [],
        }
      if (name === 'load_document') return legacy ? '' : { content: '', tag: null }
      if (name === 'mark_opened') return
      if (name !== 'search_documents') throw new Error(name)
      window.queries.push([query, offset])
      if (query === '等待')
        await new Promise((resolve) => {
          window.release = resolve
        })
      if (query === '失败') throw Error('模拟读取错误')
      await new Promise((resolve) => setTimeout(resolve, 1))
      return Array.from({ length: offset ? 3 : 30 }, (_, i) => ({
        ...doc(i + 1 + offset),
        path: '本地库',
        snippet: '正文命中 ' + query,
      }))
    },
  }
}

// Measure after the full first page and its highlights reach the DOM, then
// at the next animation frame. No Playwright polling or network in this timing.
async function measure(input) {
  const frame = () => new Promise((resolve) => requestAnimationFrame(resolve))
  const dom = []
  const frames = []
  for (let i = 0; i < 32; i++) {
    const query = '查找' + i + '项'
    const ready = new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('Missing results ' + query)), 3000)
      const observer = new MutationObserver(() => {
        const hits = document.querySelectorAll('.snippet mark')
        if (hits.length !== 30 || hits[29].textContent !== query) return
        observer.disconnect()
        clearTimeout(timer)
        resolve(performance.now())
      })
      observer.observe(document.querySelector('.modal'), {
        subtree: true,
        childList: true,
        characterData: true,
      })
    })
    const start = performance.now()
    input.value = query
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
    const readyAt = await ready
    await frame()
    if (i >= 2) {
      dom.push(readyAt - start)
      frames.push(performance.now() - start)
    }
  }
  const stats = (values) => {
    values.sort((a, b) => a - b)
    const percentile = (p) => Number(values[Math.ceil(values.length * p) - 1].toFixed(2))
    return { p50: percentile(0.5), p95: percentile(0.95) }
  }
  return { n: dom.length, domMs: stats(dom), nextFrameMs: stats(frames) }
}

async function run() {
  await serveApp(page, errors, { baseline })
  await page.addInitScript(fixture, Boolean(baseline))
  await page.goto(origin)
  const openSearch = page.locator('.library .tools button').first()
  await openSearch.click()
  const input = page.getByRole('textbox', { name: '搜索全部知识库' })
  const hits = page.locator('.snippet mark')
  const startSlowQuery = async () => {
    await input.fill('等待')
    await page.waitForFunction(() => !!window.release)
  }
  const finishSlowQuery = () =>
    page.evaluate(() => {
      window.release()
      window.release = null
    })

  console.log(baseline ? 'Baseline' : 'Current', await input.evaluate(measure))
  await input.evaluate((el) => {
    window.queries = []
    el.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
    el.value = 'zhong'
    el.dispatchEvent(new InputEvent('input', { isComposing: true, bubbles: true }))
    el.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }),
    )
  })
  await page.waitForTimeout(200)
  assert.deepEqual(await page.evaluate(() => window.queries), [])
  await input.evaluate((el) => {
    el.value = '中文'
    el.dispatchEvent(new CompositionEvent('compositionend', { data: '中文', bubbles: true }))
  })
  await hits.filter({ hasText: '中文' }).first().waitFor()
  assert.deepEqual(await page.evaluate(() => window.queries), [['中文', 0]])
  await page.getByRole('button', { name: '下一页' }).click()
  await page.waitForFunction(() => document.querySelectorAll('.entry').length === 3)
  await startSlowQuery()
  for (const term of ['一', '二', '最终']) await input.fill(term)
  await finishSlowQuery()
  await hits.filter({ hasText: '最终' }).first().waitFor()
  assert.deepEqual(await page.evaluate(() => window.queries.slice(1)), [
    ['中文', 30],
    ['等待', 0],
    ['最终', 0],
  ])
  await startSlowQuery()
  await input.fill('清除前')
  await input.fill('  ')
  await finishSlowQuery()
  await page.getByText('输入关键词，搜索全部知识库').waitFor()
  await input.fill('失败')
  await page.getByText('模拟读取错误').waitFor()
  assert.equal(await page.evaluate(() => window.queries.some(([q]) => q === '清除前')), false)

  await startSlowQuery()
  await input.press('Escape')
  await openSearch.click()
  await input.fill('回车')
  await hits.filter({ hasText: '回车' }).first().waitFor()
  await finishSlowQuery()
  await input.press('ArrowDown')
  await input.press('ArrowDown')
  assert.equal(await hits.first().textContent(), '回车')
  await input.press('Enter')
  await page.waitForFunction(() => document.querySelector('input.page-title')?.value === '笔记2')
  await page.locator('.ne-engine[contenteditable=true]:visible').waitFor()
  assert.deepEqual(errors, [])
  console.log(
    'Composition, paging, latest-only inputs, clearing, errors, reopening and Enter passed',
  )
}
try {
  await run()
} finally {
  await browser.close()
}

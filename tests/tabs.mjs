// A mixed window with 100 tabs. Only a foreground visit may ask for a body.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { installFixture } from './editor-fixture.mjs'
import { origin, serveApp } from './webkit.mjs'

const browser = await webkit.launch()
const page = await browser.newPage({ viewport: { width: 1340, height: 850 } })
const errors = []
page.setDefaultTimeout(6500)
page.on('pageerror', (e) => errors.push(e.message))
const button = (name) => page.getByRole('button', { name, exact: true })
const tab = (name) => page.getByRole('tab', { name, exact: true })
const row = (name) => page.locator('.library .document[title="' + name + '"]')
const body = page.locator('.ne-engine[contenteditable=true]:visible')
const active = (name) => page.waitForFunction((name) =>
  document.querySelector('[role=tab][aria-selected=true]')?.textContent === name, name)
const key = (chord) => page.keyboard.press(chord)
const source = page.locator('textarea.markdown-editor')
try {
  await serveApp(page, errors)
  await page.addInitScript(installFixture, '')
  await page.addInitScript(() => {
    const previous = window.__TAURI_INTERNALS__.invoke
    const root = { id: 'root', name: '本地笔记', path: '/fixture' }
    window.isTauri = true
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
    window.reads = []
    window.__TAURI_INTERNALS__.metadata = { currentWindow: { label: 'main' } }
    window.__TAURI_INTERNALS__.transformCallback = () => 1
    window.__TAURI_INTERNALS__.invoke = async (name, args) => {
      if (name.startsWith('plugin:') || name === 'watch_folder' || name === 'sync_shortcut_menu') return
      if (name === 'take_opened_folder') return null
      if (name === 'list_folders') return [root]
      if (name === 'list_folder') return { entries: [{ name: '本地.md', directory: false }], total: 1 }
      if (name === 'read_markdown') {
        window.reads.push(args.path)
        return { text: localStorage.getItem('original') || '本地文本', revision: 'a' }
      }
      if (name === 'render_markdown') return '<p>' + args.text + '</p>'
      if (name === 'edit_markdown') return { content: '<p>' + args.text + '</p>', links: {} }
      if (name === 'save_markdown') {
        localStorage.setItem('original', args.text)
        return 'b'
      }
      if (name === 'recent_documents') return []
      if (name === 'reference_changed') return
      if (name === 'search_notes') return []
      if (name === 'get_references') return {
        scanning: false, origin: args.source.folderId ? root.name : '切换测试', updatedAt: 1798200000000,
        incoming: { total: 1, pages: 1, page: 0,
          entries: [{ target: { id: 6 }, title: '文档6', label: '正文6', href: 'qimo://documents/4' }] },
        outgoing: { total: 0, pages: 0, page: 0, entries: [] },
      }
      return previous(name, args)
    }
  })
  await page.goto(origin)
  await body.waitFor()
  await row('文档2').click({ modifiers: ['Meta'] })
  await active('文档2')
  assert.equal(await tab('文档1').count(), 1)
  await row('文档3').dispatchEvent('auxclick', { button: 1 })
  await tab('文档3').waitFor()
  assert.deepEqual(await page.evaluate(() => window.loads), [1, 2])
  await active('文档2')
  await tab('文档1').click({ button: 'right' })
  await button('固定标签页').click()
  await tab('文档1').click()
  await row('文档4').click()
  await active('文档4')
  assert.equal(await tab('文档1').count(), 1)
  await key('Meta+t')
  await page.locator('.blank-tab').waitFor()
  await key('Meta+w')
  await active('文档4')
  await key('Control+Tab')
  await active('文档1')
  await key('Control+Shift+Tab')
  await active('文档4')
  await body.click()
  await page.keyboard.insertText('不可丢失')
  await page.evaluate(() => { window.rejectSave = true })
  await key('Meta+w')
  await page.locator('.save.failed').waitFor()
  await active('文档4')
  await page.evaluate(() => { window.rejectSave = false })
  await key('Meta+w')
  await active('文档3')
  await key('Meta+Shift+t')
  await active('文档4')
  assert.match(await body.innerText(), /不可丢失/)
  console.log('Background opens, pinning, cycling, failed save and reopen passed')
  await body.evaluate((el) => { window.activeEngine = el })
  await button('专注模式').click()
  await page.locator('.workspace.focused').waitFor()
  const exitHint = page.locator('.focus-hint[role=status]')
  assert.equal(await exitHint.textContent(), '按 Esc 退出专注模式')
  assert.equal(await exitHint.evaluate((el) => getComputedStyle(el).pointerEvents), 'none')
  assert.equal(await page.locator('.library').isVisible(), false)
  await page.mouse.move(400, 300)
  const tools = page.locator('.doc-layer:not([inert]) .toolbar-slot:not([hidden])')
  assert.equal(await tools.evaluate((el) => getComputedStyle(el).visibility), 'hidden')
  assert.equal(await page.evaluate(() => document.elementFromPoint(400, 72)?.closest('.toolbar-slot')), null)
  await page.mouse.move(400, 4)
  await tools.waitFor()
  assert.equal(await tools.evaluate((el) => getComputedStyle(el).clipPath), 'none')
  await page.mouse.move(400, 300)
  await body.click()
  await page.keyboard.insertText('专注输入')
  await page.evaluate(() => window.dispatchEvent(new Event('qimo-insert-link')))
  await page.locator('.reference-picker').waitFor()
  await key('Escape')
  await page.locator('.reference-picker').waitFor({ state: 'hidden' })
  assert.equal(await page.locator('.workspace.focused').count(), 1)
  await key('Escape')
  await page.locator('.workspace:not(.focused)').waitFor()
  assert.equal(await exitHint.count(), 0)
  assert.ok(await body.evaluate((el) => window.activeEngine === el))
  assert.match(await body.innerText(), /专注输入/)
  await page.setViewportSize({ width: 800, height: 720 })
  await button('知识网络').click()
  const network = page.getByRole('dialog', { name: '知识网络' })
  await network.waitFor()
  await network.getByText('被引用(1)').waitFor()
  await button('引用了(0)').click()
  await network.getByText('本文档暂未引用其他文档').waitFor()
  await button('帮助文档').click()
  await key('Escape')
  assert.ok(await network.isVisible())
  await button('关闭知识网络').click()
  await network.waitFor({ state: 'hidden' })
  await key('Control+Meta+b')
  await page.locator('.reference-item strong').click({ modifiers: ['Meta', 'Shift'] })
  await tab('文档6').waitFor()
  await active('文档4')
  assert.ok(await network.isVisible())
  await key('Escape')
  await network.waitFor({ state: 'hidden' })
  await page.locator('.library').waitFor()
  await page.setViewportSize({ width: 1340, height: 850 })
  await tab('文档6').click()
  await page.locator('.search-find').waitFor()
  assert.equal(await page.locator('.search-find input').inputValue(), '正文6')
  await key('Escape')
  await tab('文档4').click()
  await active('文档4')
  const title = page.locator('input.page-title:visible')
  await title.fill('改过标题的文档')
  await title.evaluate((field) => field.setSelectionRange(3, 3))
  await tab('文档1').click()
  await active('文档1')
  await tab('改过标题的文档').click()
  await page.waitForFunction(() =>
    document.activeElement.matches('input.page-title') && document.activeElement.selectionStart === 3)
  await key('Meta+,')
  await button('正文与排版').click()
  await page.getByLabel('正文宽度', { exact: true }).selectOption('wide')
  await page.getByLabel('正文字号').press('ArrowRight')
  await key('Escape')
  const style = await body.evaluate((el) => [getComputedStyle(el).fontSize, el.closest('article').clientWidth])
  assert.equal(style[0], '17px')
  assert.ok(style[1] > 900)
  await button('打开文件夹 本地笔记').click()
  await page.locator('.folder-tree').getByText('本地.md', { exact: true }).click({ modifiers: ['Meta'] })
  await page.locator('.markdown-body p').waitFor()
  assert.equal(await page.locator('.markdown-body').evaluate((el) => getComputedStyle(el).fontSize), '17px')
  await button('编辑').click()
  await body.waitFor()
  await button('源码').click()
  await source.fill('保留 ![截图](./img/1.png)')
  await source.evaluate((field) => field.setSelectionRange(3, 3))
  await tab('文档1').click()
  await active('文档1')
  assert.equal(await page.evaluate(() => localStorage.getItem('original')), '保留 ![截图](./img/1.png)')
  await tab('本地.md').click()
  await source.waitFor()
  await page.waitForFunction(() => document.querySelector('.markdown-editor')?.selectionStart === 3)
  await button('知识网络').click()
  await network.locator('.network-info').getByText('本地笔记').waitFor()
  await network.locator('.network-node.hub').getByText('本地.md').waitFor()
  await button('放大').click()
  const plane = network.locator('.network-plane')
  assert.match(await plane.evaluate((el) => el.style.transform), /scale\(1\.25\)/)
  await button('重置视图').click()
  await key('Escape')
  await network.waitFor({ state: 'hidden' })
  await page.waitForFunction(() => document.activeElement.matches('.markdown-editor') && document.activeElement.selectionStart === 3)
  assert.equal(await source.inputValue(), '保留 ![截图](./img/1.png)')
  await key('Meta+Shift+F11')
  await page.locator('.workspace.focused').waitFor()
  await exitHint.waitFor()
  await exitHint.waitFor({ state: 'detached' })
  assert.equal(await page.locator('.workspace.focused').count(), 1)
  await key('Escape')
  await key('Meta+f')
  await page.locator('.search-find').waitFor()
  await key('Escape')
  await page.reload()
  await source.waitFor()
  assert.equal(await source.inputValue(), '保留 ![截图](./img/1.png)')
  assert.deepEqual(await page.evaluate(() => window.loads), [])
  await button('最近访问').click()
  await page.locator('.modal .entry').getByText('本地.md', { exact: true }).waitFor()
  await key('Escape')
  console.log('Focus, typography, original Markdown, source caret and lazy restart passed')
  await page.evaluate(() => {
    window.addEventListener('pagehide', () => {
      const items = Array.from({ length: 100 }, (_, i) =>
        ({ key: 'd:' + (i + 1), note: { id: i + 1, title: '文档' + (i + 1), baseId: 1 } }))
      localStorage.removeItem('currentFolder')
      localStorage.setItem('tabs.v1', JSON.stringify({ items, active: 'd:1' }))
    })
  })
  await page.reload()
  await body.waitFor()
  assert.equal(await page.getByRole('tab').count(), 100)
  assert.deepEqual(await page.evaluate(() => window.loads), [1])
  await button('所有标签页').click()
  await page.locator('.all-tabs input').fill('文档5')
  await key('Enter')
  await active('文档5')
  assert.ok(await page.locator('.doc-layer').count() <= 3)
  await tab('文档5').click({ button: 'right' })
  await button('关闭其他标签页').click()
  assert.equal(await page.getByRole('tab').count(), 0)
  assert.deepEqual(errors, [])
  console.log('100 restored tabs, one initial body read, filtered picker and close-others passed')
} catch (error) {
  console.error(errors, (await page.locator('body').innerText()).slice(0, 450))
  throw error
} finally {
  await browser.close()
}

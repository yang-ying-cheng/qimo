import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { installFixture } from './editor-fixture.mjs'
import { origin, serveApp, serveImages } from './webkit.mjs'

// The real editor runs against browser-local notes and an in-memory clipboard.
const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
page.setDefaultTimeout(6500)
const errors = []
page.on('pageerror', (e) => {
  errors.push(e.message)
  console.log(e.stack?.slice(0, 280))
})
const body = page.locator('.ne-engine[contenteditable=true]:visible')
const blocks = body.locator(':scope > [ne-role="render-unit"][id]')
const handle = page.locator('.block-handle')
const menu = page.locator('.block-menu:not(.secondary)')
const item = (name) => page.getByRole('menuitem', { name, exact: true })
const press = (key) => page.keyboard.press(key)
const shot = async (name) => {
  if (process.env.QIMO_PREVIEWS)
    await page.screenshot({ path: process.env.QIMO_PREVIEWS + '/' + name + '.png' })
}
const texts = async () => (await blocks.allTextContents()).map((text) => text.trimEnd())
const open = async (i) => {
  await blocks.nth(i).hover()
  await handle.click()
  await menu.waitFor()
}
const action = async (i, name, option) => {
  await open(i)
  if (option) await item(name).hover()
  await item(option || name).click()
  await menu.waitFor({ state: 'hidden' })
}
async function drag(from, to, after, offset = 0) {
  await blocks.nth(from).hover()
  const grab = await handle.boundingBox()
  const dest = await blocks.nth(to).boundingBox()
  await page.mouse.move(grab.x + 10, grab.y + 10)
  await page.mouse.down()
  await page.mouse.move(dest.x + 32, dest.y + (after ? dest.height - 3 + offset : 3), { steps: 12 })
  await page.locator('.block-drop').waitFor()
  await page.mouse.up()
}

try {
  await serveApp(page, errors, { baseline: process.env.QIMO_BASELINE_DIST })
  const icon = await serveImages(page, /^\/(images|preview|originals)\/42$/)
  await page.addInitScript(installFixture, icon.toString('base64'))
  await page.addInitScript(() => {
    if (!localStorage.getItem('fixtures')) {
      window.notes[1].content =
        '<p><span>表格前</span></p><table><tbody><tr><td><p><span>单元格一</span></p></td><td><p><span>单元格二</span></p></td></tr></tbody></table><p><span>表格后</span></p>'
      window.notes[2].content = Array.from(
        { length: 2000 },
        (_, i) => '<p><span>第' + i + '段</span></p>',
      ).join('')
      window.notes[3].content = '<p><span>最后一段</span></p>'
      window.notes[0].title = '图书设计笔记'
      window.notes[0].content =
        '<h1><span>图书排版</span></h1><h2><span>1. 封面图</span></h2><p><strong><span>页面</span></strong><span>布局</span></p><p><span>章节划分</span></p><p><span>页边设置</span></p>'
    }
    const exec = document.execCommand.bind(document)
    document.execCommand = (name, ...args) => {
      if (name !== 'copy') return exec(name, ...args)
      if (window.blocked) return false
      const data = new DataTransfer()
      const event = new ClipboardEvent('copy', { bubbles: true, cancelable: true })
      Object.defineProperty(event, 'clipboardData', { value: data })
      const target = getSelection().anchorNode
      target.dispatchEvent(event)
      window.copied = Object.fromEntries(
        Array.from(data.types, (type) => [type, data.getData(type)]),
      )
      return event.defaultPrevented
    }
  })
  await page.goto(origin)
  await body.waitFor()
  // Check event cancellation without opening a native WebKit menu over the editor.
  const bodyMenuAllowed = await blocks
    .nth(2)
    .evaluate((block) =>
      block.dispatchEvent(
        new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2 }),
      ),
    )
  assert.ok(bodyMenuAllowed)
  assert.equal(await menu.count(), 0)

  await open(2)
  await shot('blocks')
  const actions = await menu.getByRole('menuitem').allTextContents()
  await press('Escape')

  await blocks.nth(2).hover()
  await handle.evaluate((el) => {
    el.addEventListener('contextmenu', (event) => {
      window.blockMenuPrevented = event.defaultPrevented
    })
  })
  await handle.click({ button: 'right' })
  assert.equal(await page.evaluate(() => window.blockMenuPrevented), true)
  assert.deepEqual(await menu.getByRole('menuitem').allTextContents(), actions)
  await handle.click({ button: 'right' })
  assert.ok(await menu.isVisible())
  await press('Escape')

  await blocks.nth(2).hover()
  await handle.hover()
  await handle.click({ modifiers: ['Control'] })
  assert.deepEqual(await menu.getByRole('menuitem').allTextContents(), actions)
  console.log('Left click, right click and Control-click share the block menu')
  await item('转化为').hover()
  await item('标题 3').waitFor()
  await shot('convert')
  await item('标题 3').click()
  await body.locator('ne-h3').waitFor()
  assert.equal(
    await body
      .locator('ne-h3')
      .innerText()
      .then((text) => text.trimEnd()),
    '页面布局',
  )
  await press('Meta+z')
  await body.locator('ne-p [ne-bold=true]').waitFor()
  console.log('Convert/undo OK', await texts())
  await open(2)
  await item('缩进').hover()
  await item('增加缩进').waitFor()
  await shot('indent')
  await item('增加缩进').click()
  assert.equal(await blocks.nth(2).getAttribute('ne-indent'), '1')
  await action(2, '缩进', '减少缩进')
  assert.equal(await blocks.nth(2).getAttribute('ne-indent'), null)
  await page.getByRole('textbox', { name: '文档标题' }).focus()
  await action(2, '在下方添加', '任务列表')
  await page.keyboard.insertText('新任务')
  assert.match((await texts())[3], /新任务/)
  console.log('Indent, outdent and add OK', await texts())
  await action(3, '删除')
  await page.getByRole('textbox', { name: '文档标题' }).focus()
  await action(2, '复制')
  const clipboard = await page.evaluate(() => window.copied)
  assert.equal(clipboard['text/plain'].trim(), '页面布局')
  assert.match(clipboard['text/html'], /页面/)
  await action(2, '剪切')
  assert.ok(!(await texts()).includes('页面布局'))
  await press('Meta+z')
  assert.equal((await texts())[2], '页面布局')
  const prev = await texts()
  await drag(2, 4, true, 60)
  assert.equal((await texts())[4], '页面布局')
  await press('Meta+z')
  assert.deepEqual(await texts(), prev)
  await press('Meta+Shift+z')
  assert.equal((await texts())[4], '页面布局')
  await drag(4, 1, false)
  assert.equal((await texts())[1], '页面布局')
  console.log('Move, undo, redo and reverse drag OK')
  await action(1, '转化为', '引用')
  await body.locator('ne-quote').waitFor()
  await action(1, '转化为', '有序列表')
  assert.equal(await blocks.nth(1).evaluate((e) => e.localName), 'ne-oli')
  await action(1, '转化为', '正文')
  await page.keyboard.insertText('接着写')
  assert.match((await texts())[1], /页面布局接着写/)
  await press('Meta+s')
  await page.waitForFunction(() => window.notes[0].content.includes('接着写'))
  const saved = await texts()
  await page.reload()
  await body.waitFor()
  assert.deepEqual(await texts(), saved)
  console.log('Convert, continue typing and reopen OK')

  await open(2)
  await item('在下方添加').hover()
  await item('图片').waitFor()
  const panel = page.locator('.block-menu.secondary')
  assert.doesNotMatch(await panel.innerText(), /语雀|AI|附件|画板|流程图|思维导图|数据表/)
  await shot('insert')
  await page.evaluate(() => (document.documentElement.dataset.theme = 'dark'))
  await shot('insert-dark')
  await page.evaluate(() => (document.documentElement.dataset.theme = 'light'))
  await item('表格').hover()
  const cell = page.getByRole('gridcell', { name: '2 行 4 列', exact: true })
  await cell.hover()
  await shot('table')
  await cell.click()
  await blocks.nth(3).locator('table').first().waitFor()
  await press('Meta+s')
  await page.waitForFunction(() => window.notes[0].content.includes('<table'))
  const markup = await page.evaluate(() => window.notes[0].content)
  assert.equal(markup.match(/<tr\b/g).length, 2)
  assert.equal(markup.match(/<td\b/g).length, 8)
  await press('Meta+z')
  assert.deepEqual(await texts(), saved)
  for (const option of ['高亮块', '分栏', '折叠块', '代码块']) {
    await action(1, '转化为', option)
    const target = blocks.nth(1)
    if (option === '代码块') await target.locator('.cm-content').first().waitFor()
    assert.match(await target.textContent(), /页面布局接着写/)
    console.log(option, await target.evaluate((el) => el.localName))
    await press('Meta+z')
    await body.locator('ne-p').getByText('页面布局接着写').first().waitFor()
    assert.deepEqual(await texts(), saved)
  }

  await action(1, '在下方添加', '状态')
  await blocks.nth(2).locator('ne-card[data-card-name="label"]').waitFor()
  await page.waitForFunction(() => document.activeElement.tagName === 'INPUT')
  await page.keyboard.insertText('已完成')
  await press('Enter')
  await blocks.nth(2).getByText('已完成').first().waitFor()
  await action(2, '删除')
  assert.deepEqual(await texts(), saved)
  console.log('Local status inserted and edited')

  const switchNote = async (i) => {
    await page
      .locator('.library .document')
      .getByText('文档' + i, { exact: true })
      .click()
    await page.waitForFunction(
      (i) => document.querySelector('.page-title:not([inert] *)')?.value === '文档' + i,
      i,
    )
    await body.waitFor()
  }
  await switchNote(2)

  await open(1)
  assert.ok(await item('转化为').isDisabled())
  await press('Escape')
  const table = blocks.nth(1)
  const preview = page.locator('.block-controls .block-table-preview')
  const opacity = (locator) => locator.evaluate((el) => Number(getComputedStyle(el).opacity))
  const originalOrder = await texts()
  await table.hover()
  // Cross the preceding line as the cursor moves diagonally to the grip.
  const tableGrip = await handle.boundingBox()
  await page.mouse.move(tableGrip.x + 12, tableGrip.y + 12, { steps: 24 })
  await body.locator('ne-table-hole.block-table-hover').waitFor()
  assert.equal(await preview.count(), 0)
  await shot('table-hover')
  await page.mouse.down()
  await page.mouse.move(tableGrip.x + 32, tableGrip.y + 20)
  await preview.waitFor()
  const faded = await opacity(table)
  assert.ok(faded > 0 && faded < 0.5)
  assert.equal(await opacity(handle), 0)
  assert.match(await preview.textContent(), /单元格一.*单元格二/s)
  assert.ok(await preview.evaluate((el) => el.inert || el.getAttribute('aria-hidden') === 'true'))
  assert.equal(await preview.evaluate((el) => getComputedStyle(el).pointerEvents), 'none')
  const firstPosition = await preview.boundingBox()
  await page.mouse.move(tableGrip.x + 56, tableGrip.y + 50)
  await page.waitForFunction(({ x, y }) => {
    const rect = document.querySelector('.block-table-preview')?.getBoundingClientRect()
    return rect && Math.abs(rect.x - x - 24) < 1 && Math.abs(rect.y - y - 30) < 1
  }, firstPosition)
  await shot('table-drag')
  await press('Escape')
  await page.mouse.up()
  await preview.waitFor({ state: 'detached' })
  assert.equal(await opacity(table), 1)
  assert.equal(await body.locator('.block-table-dragging, .block-table-hover').count(), 0)
  assert.deepEqual(await texts(), originalOrder)
  await drag(1, 0, false)
  assert.equal(await preview.count(), 0)
  assert.equal(await opacity(blocks.first()), 1)
  assert.match((await texts())[0], /单元格一.*单元格二/s)
  await press('Meta+z')
  assert.deepEqual(await texts(), originalOrder)
  console.log('Table handle, moving preview, cancel, drop and undo OK')
  await switchNote(3)
  assert.ok((await blocks.count()) < 2000)
  await drag(1, 4, true)
  assert.equal((await texts())[4], '第1段')
  await press('Meta+z')
  assert.equal((await texts())[1], '第1段')
  // Drag to the lower edge and let the virtual viewport recycle the source node.
  await blocks.nth(1).hover()
  const grip = await handle.boundingBox()
  await page.mouse.move(grip.x + 10, grip.y + 10)
  await page.mouse.down()
  await page.mouse.move(grip.x + 65, 800, { steps: 5 })
  await page.waitForFunction(
    () => document.querySelector('.page-scroll:not([inert] *)').scrollTop > 850,
  )
  await page.mouse.move(grip.x + 65, 550)
  await page.locator('.block-drop').waitFor()
  await page.mouse.up()
  await press('Meta+s')
  await page.waitForFunction(
    () => window.notes[2].content.indexOf('第1段') > window.notes[2].content.indexOf('第20段'),
  )
  assert.equal(await page.evaluate(() => window.notes[2].content.match(/第\d+段/g).length), 2000)
  console.log('Virtual scrolling OK')
  await page.setViewportSize({ width: 1220, height: 960 })
  await switchNote(5)
  await blocks.first().click()
  await page.evaluate(() => window.pasteImage())
  await body.locator('img.ne-image').first().waitFor()
  await page.waitForFunction(() =>
    decodeURIComponent(window.notes[4].content).includes('images/42'),
  )
  const picBlock = await blocks.evaluateAll((nodes) =>
    nodes.findIndex((node) => node.querySelector('img.ne-image')),
  )
  assert.ok(picBlock >= 0)
  await action(picBlock, '复制')
  assert.match(
    decodeURIComponent(await page.evaluate(() => window.copied['text/lake'])),
    /images\/42/,
  )
  const last = (await blocks.count()) - 1
  await drag(picBlock, last, true)
  assert.equal(await blocks.last().locator('img.ne-image').count(), 1)
  await press('Meta+z')
  await blocks.nth(picBlock).locator('img.ne-image').waitFor()
  assert.equal(await page.evaluate(() => window.imageWrites), 1)
  console.log('Image copy, move and undo OK')
  await switchNote(6)
  const chooser = page.waitForEvent('filechooser')
  await action(0, '在下方添加', '图片')
  const imagePicker = await chooser
  assert.equal(await blocks.count(), 3)
  await imagePicker.setFiles('tests/fixtures/note-512.png')
  await blocks.nth(1).locator('img.ne-image').first().waitFor()
  await page.waitForFunction(() =>
    decodeURIComponent(window.notes[5].content).includes('images/42'),
  )
  assert.equal((await texts())[2], '大纲6')
  console.log('Image inserted below target block')
  await switchNote(4)
  await open(0)
  await press('ArrowDown')
  await press('ArrowRight')
  assert.equal(
    await page.evaluate(() => document.activeElement.getAttribute('aria-label')),
    '标题 1',
  )
  await press('Escape')
  await menu.waitFor({ state: 'hidden' })
  await page.evaluate(() => {
    window.blocked = true
  })
  await action(0, '剪切')
  assert.deepEqual(await texts(), ['最后一段'])
  await action(0, '删除')
  assert.equal(await blocks.count(), 1)
  await page.keyboard.insertText('可以继续编辑')
  assert.deepEqual(await texts(), ['可以继续编辑'])
  console.log('Keyboard, failed cut and last block OK')
  await page.getByRole('button', { name: '发布', exact: true }).click()
  await body.waitFor({ state: 'hidden' })
  await page.getByText('可以继续编辑', { exact: true }).first().hover()
  assert.equal(await handle.count(), 0)
  assert.deepEqual(errors, [])
} catch (error) {
  console.log(
    await texts(),
    await page
      .locator('body')
      .innerText()
      .then((t) => t.slice(-290)),
    errors,
  )
  await shot('error')
  throw error
} finally {
  await browser.close()
}

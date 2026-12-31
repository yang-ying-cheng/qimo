import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

function fixture() {
  const docs = [
    { id: 1, title: '出版测试', content: '<p><span>原文</span></p>', baseId: 1, parentId: null },
    {
      id: 2, title: '另一个文档', baseId: 1, parentId: null,
      content: '<h2><span>章节一</span></h2>' +
        Array.from({ length: 80 }, (_, i) => '<p><span>正文滚动 ' + i + '</span></p>').join(''),
    },
    { id: 3, title: '目的地', content: '', baseId: 2, parentId: null, hasChildren: true },
    { id: 4, title: '子目录', content: '', baseId: 2, parentId: 3 },
  ]
  const books = [{ id: 1, name: '阅读' }, { id: 2, name: '归档' }]
  const children = (base, parent) => docs.filter((d) => d.baseId === base && d.parentId === parent)
  const callbacks = new Map()
  let callbackId = 0
  window.docs = docs
  window.calls = []
  window.__TAURI_INTERNALS__ = {
    transformCallback(callback) {
      callbacks.set(++callbackId, callback)
      return callbackId
    },
    unregisterCallback(id) {
      callbacks.delete(id)
    },
    async invoke(name, args = {}) {
      const { id, baseId, parentId } = args
      const note = docs.find((d) => d.id === id)
      window.calls.push([name, id, args.format])
      switch (name) {
        case 'load_workspace': {
          const active = docs.find((d) => d.id === args.focusId) ?? docs[0]
          const ancestors = [active]
          while (ancestors[0].parentId)
            ancestors.unshift(docs.find((d) => d.id === ancestors[0].parentId))
          return structuredClone({
            books, baseId: active.baseId, activeId: active.id,
            docs: children(active.baseId, null), ancestors,
          })
        }
        case 'list_children':
          return structuredClone(children(baseId, parentId))
        case 'mark_opened':
          return
        case 'create_document':
          docs.push({ id: 5, title: '未命名文档', content: '', baseId, parentId, new: true })
          return 5
        case 'load_document': {
          const { content, title } = (args.draft || note.new) && note.draft ? note.draft : note
          return {
            title, published: !note.new, hasDraft: !!note.draft || !!note.new,
            content: args.known === content ? null : content, tag: content || null,
          }
        }
        case 'save_document':
          if (window.holdSave) await new Promise((resolve) => { window.releaseSave = resolve })
          note.draft = args
          if (note.new) note.title = args.title
          return args.content
        case 'set_document_tasks': {
          window.taskWrites.push(args)
          if (window.holdSave) await new Promise((resolve) => { window.releaseSave = resolve })
          if (window.rejectTasks) throw new Error('模拟待办写入失败')
          const body = document.createElement('template')
          body.innerHTML = note.content
          const cards = body.content.querySelectorAll('card[name="checkbox"]')
          for (const { index, checked } of args.tasks) {
            cards[index].setAttribute('value', 'data:' + checked)
          }
          note.content = body.innerHTML
          return
        }
        case 'publish_document':
          if (window.rejectPublish) throw new Error('模拟发布失败')
          if (note.draft) Object.assign(note, note.draft)
          delete note.draft
          delete note.new
          return
        case 'document_info':
          return { title: note.title, book: '阅读', path: '', characters: 23, images: 1,
            attachments: 2, bytes: 7500, createdAt: null, updatedAt: Date.now() }
        case 'export_document': {
          const deliver = callbacks.get(args.onProgress.id)
          if (args.format === 'print') {
            deliver({ index: 0, end: true })
            return false
          }
          window.exportTask = args.taskId
          window.channelReleased = () => !callbacks.has(args.onProgress.id)
          let index = 0
          window.progress = (step, stage) => deliver({
            index: index++,
            message: { title: note.title, done: 0, total: 1, images: 2, attachments: 0, step, steps: 4, stage },
          })
          return new Promise((resolve) => {
            window.finishExport = (success) => {
              deliver({ index, end: true })
              window.finishExport = undefined
              resolve(success)
            }
          })
        }
        case 'cancel_export':
          // Stopping the worker and removing staged files can outlive this IPC.
          if (window.failStop) throw new Error('模拟停止失败')
          window.cancelledTask = args.taskId
          return
        case 'duplicate_document':
          docs.push({ ...note, id: 6, title: note.title + '（副本）' })
          return 6
        case 'relocate_document':
          Object.assign(note, { baseId, parentId })
          return
        case 'branch_size':
          return 1
        case 'trash_document':
          docs.splice(docs.indexOf(note), 1)
          return
        default:
          throw new Error(name)
      }
    },
  }
}

const browser = await webkit.launch()
const page = await browser.newPage({ viewport: { width: 1280, height: 768 } })
const errors = []
page.on('pageerror', (error) => errors.push(error.message))
page.setDefaultTimeout(6000)
const button = (name) => page.getByRole('button', { name, exact: true })
const press = (key) => page.keyboard.press(key)
const layer = page.locator('.doc-layer:not([inert])')
const heading = layer.locator('h1.page-title')
const title = page.getByRole('textbox', { name: '文档标题' })
const edit = page.locator('.ne-engine[contenteditable=true]:visible')
const count = (cmd) => page.evaluate((name) => calls.filter(([n]) => name === n).length, cmd)
const info = layer.locator('.writing > aside.doc-side.doc-info[aria-label="文档信息"]')
const actions = layer.locator('.writing > aside.doc-side.doc-more[aria-label="文档操作"]')
const outline = layer.locator('.writing > .outline')
const more = async () => {
  await button('更多').click()
  await actions.waitFor()
  assert.equal(await info.count(), 0)
  assert.equal(await outline.count(), 0)
}
const previews = process.env.QIMO_PREVIEWS

async function expectOutline() {
  await outline.waitFor()
  assert.equal(await page.locator('.doc-side').count(), 0)
}

async function checkActionList(expanded = false) {
  const labels = ['打印', '导出', '复制', '移动', '删除']
  if (expanded) labels.splice(2, 0, 'MD 格式', 'PDF 格式')
  const rows = await actions.evaluate((panel) => {
    const area = panel.getBoundingClientRect()
    return Array.from(panel.querySelectorAll('.doc-commands button'), (button) => {
      const box = button.getBoundingClientRect()
      return {
        label: button.textContent.trim(),
        top: box.top, bottom: box.bottom,
        inside: box.left >= area.left && box.right <= area.right && box.width > 0,
      }
    }).filter((row) => row.bottom > row.top)
  })
  assert.deepEqual(rows.map((row) => row.label), labels)
  assert(rows.every((row, index) => row.inside && (!index || row.top >= rows[index - 1].bottom)))
}

async function checkExportProgress(markdown) {
  const dialog = page.getByRole('dialog')
  const bar = dialog.getByRole('progressbar', { name: '导出进度' })
  await page.waitForFunction(() => !!window.finishExport)
  assert.ok(await page.evaluate(() => Number.isInteger(window.exportTask)))
  await page.evaluate(() => window.progress(1, '处理资源'))
  await dialog.locator('h3').filter({ hasText: '正在导出' }).waitFor()
  await bar.waitFor()
  assert.equal(await bar.evaluate((el) => el.position), 0.25)
  const box = await dialog.boundingBox()
  const viewport = page.viewportSize()
  assert.ok(Math.abs(box.x + box.width / 2 - viewport.width / 2) < 2)
  assert.ok(Math.abs(box.y + box.height / 2 - viewport.height / 2) < 2)
  if (markdown) {
    // Let the workspace's delayed busy notice fire while progress is visible.
    await page.waitForTimeout(500)
    assert.equal(await page.locator('.notice').count(), 0)
    if (previews) await page.screenshot({ path: previews + '/export-progress.png' })
  }
  await button('关闭导出').click()
  await button('停止导出').waitFor()
  assert.equal(await count('cancel_export'), 0)
  if (markdown) {
    if (previews) await page.screenshot({ path: previews + '/export-confirm.png' })
    await button('继续导出').click()
    await page.evaluate(() => window.progress(2, '写入文档'))
    await dialog.getByText(/写入文档/).waitFor()
    assert.equal(await bar.evaluate((el) => el.position), 0.5)
    await press('Escape')
    await button('停止导出').waitFor()
    // Completion wins if the worker finishes before confirmation.
    await page.evaluate(() => window.finishExport(true))
    assert.equal(await count('cancel_export'), 0)
  } else {
    await page.evaluate(() => { window.failStop = true })
    await button('停止导出').click()
    await dialog.getByRole('alert').filter({ hasText: '模拟停止失败' }).waitFor()
    await page.evaluate(() => {
      window.failStop = false
      window.progress(2, '正在生成 PDF')
    })
    await dialog.getByText('正在生成 PDF').waitFor()
    await button('取消导出').click()
    await button('停止导出').click()
    await button('正在停止…').waitFor()
    await press('Escape')
    assert.equal(await count('cancel_export'), 2)
    assert.ok(await page.evaluate(() => window.cancelledTask === window.exportTask))
    assert.ok(await page.locator('.workspace[inert]').count())
    await page.evaluate(() => window.finishExport(false))
  }
  await dialog.waitFor({ state: 'hidden' })
  assert.ok(await page.evaluate(() => window.channelReleased()))
  await page.locator('.workspace:not([inert])').waitFor()
}

async function checkDocumentPanels() {
  await heading.getByText('另一个文档').waitFor()
  assert.equal(await outline.count(), 0)
  const reads = await count('load_document')
  const paragraph = layer.getByText('正文滚动 41', { exact: true })
  await paragraph.click()
  const scroller = await layer.locator('.page-scroll').elementHandle()
  const originalText = await paragraph.elementHandle()
  const top = await scroller.evaluate((el) => el.scrollTop)
  assert(top > 0)

  // A panel can open while the outline is hidden. It stays open during reading.
  await button('文档信息').click()
  await info.getByText('另一个文档', { exact: true }).waitFor()
  assert.equal(await outline.count(), 0)
  await paragraph.click()
  assert(await info.isVisible())
  await button('文档信息').click()
  await expectOutline()
  await outline.getByText('章节一', { exact: true }).waitFor()
  await more()
  await checkActionList()
  await button('更多').click()
  await expectOutline()
  await more()
  await button('文档信息').click()
  await info.waitFor()
  assert.equal(await actions.count(), 0)
  assert.equal(await outline.count(), 0)
  await more()
  await button('关闭更多').click()
  await expectOutline()
  assert(await originalText.evaluate((el) => el.isConnected))
  assert.equal(await scroller.evaluate((el) => el.isConnected && el.scrollTop), top)
  assert.equal(await count('load_document'), reads)

  await button('文档信息').click()
  await info.waitFor()
  await button('出版测试').click()
  await heading.getByText('出版测试').waitFor()
  assert.equal(await page.locator('.doc-side').count(), 0)
  await button('文档信息').click()
  await info.getByText('出版测试', { exact: true }).waitFor()
  assert.doesNotMatch(await info.innerText(), /另一个文档/)
  await button('关闭文档信息').click()
  await expectOutline()

  const viewport = page.viewportSize()
  await page.setViewportSize({ width: 780, height: 540 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.locator('html[data-theme=dark]').waitFor()
  const width = await scrollerWidth()
  await more()
  await press('ArrowDown')
  await press('ArrowRight')
  await actions.getByText('MD 格式').waitFor()
  await checkActionList(true)
  assert.equal(await scrollerWidth(), width)
  if (previews) await page.screenshot({ path: previews + '/more-dark.png' })
  await press('ArrowLeft')
  assert.equal(await actions.getByText('MD 格式').count(), 0)
  await button('文档信息').click()
  await info.getByText('7.5 KB').waitFor()
  assert(await info.evaluate((el) => el.scrollWidth <= el.clientWidth))
  assert(await info.evaluate((el) => Array.from(el.querySelectorAll('h3, h4'))
    .every((heading) => getComputedStyle(heading).color === getComputedStyle(el).color)))
  if (previews) await page.screenshot({ path: previews + '/info-dark.png' })
  await button('切换大纲').click()
  await expectOutline()
  await page.setViewportSize(viewport)
  await page.emulateMedia({ colorScheme: 'light' })

  function scrollerWidth() {
    return layer.locator('.page-scroll').evaluate((el) => el.clientWidth)
  }
}

async function checkReadingTasks() {
  await page.reload()
  await heading.getByText('出版测试').waitFor()
  await page.evaluate(() => {
    const rows = ['id="task-a"', 'data-lake-id="task-b"', ''].map((id) =>
      '<li class="lake-list-node lake-list-task" ' + id + '>' +
      '<card type="inline" name="checkbox" value="data:false"></card><span>同名待办</span></li>')
    docs[1].content = '<ul class="lake-list">' + rows.join('') + '</ul>'
    window.taskWrites = []
    window.holdSave = true
  })
  await button('另一个文档').click()
  const boxes = layer.locator('ne-tli-i.ne-checkbox')
  const states = () => boxes.evaluateAll((items) =>
    items.map((item) => item.classList.contains('ne-checkbox-checked')))
  await boxes.first().waitFor()
  assert.equal(await boxes.first().evaluate((el) => getComputedStyle(el).cursor), 'pointer')
  await layer.locator('ne-tli-c').first().click()
  assert.deepEqual(await states(), [false, false, false])

  // A slow write must not block the next check or lose a subsequent uncheck.
  await boxes.nth(1).click()
  await page.waitForFunction(() => window.releaseSave)
  assert.deepEqual(await states(), [false, true, false])
  assert.deepEqual(await page.evaluate(() => taskWrites[0]), {
    id: 2, tasks: [{ id: 'task-b', index: 1, checked: true }],
  })
  await boxes.nth(1).click()
  await boxes.nth(2).click()
  assert.deepEqual(await states(), [false, false, true])
  assert.equal(await count('set_document_tasks'), 1)
  assert.equal(await edit.count(), 0)
  await page.evaluate(() => { window.holdSave = false; releaseSave() })
  await button('出版测试').click()
  await heading.getByText('出版测试').waitFor()
  await button('另一个文档').click()
  await boxes.first().waitFor()
  assert.deepEqual(await states(), [false, false, true])

  await page.evaluate(() => { window.rejectTasks = true })
  await boxes.first().click()
  await page.getByText(/模拟待办写入失败/).waitFor()
  assert.deepEqual(await states(), [false, false, true])
  await page.evaluate(() => { window.rejectTasks = false })
  await boxes.nth(1).click()
  await button('编辑').click()
  await edit.waitFor()
  assert.deepEqual(await states(), [false, true, true])
  assert.equal(await count('save_document'), 0)
  assert.equal(await count('publish_document'), 0)

  // A tiled viewer mounts sections progressively. The ordinal must include
  // the tasks outside the viewport, even when the visible labels repeat.
  await button('出版测试').click()
  await heading.getByText('出版测试').waitFor()
  await page.evaluate(() => {
    const rows = Array.from({ length: 480 }, (_, i) =>
      '<li class="lake-list-node lake-list-task" id="row-' + i + '">' +
      '<card type="inline" name="checkbox" value="data:false"></card><span>同名</span></li>')
    docs[1].content = '<ul class="lake-list">' + rows.join('') + '</ul>'
  })
  await button('另一个文档').click()
  await boxes.first().waitFor()
  await layer.locator('.page-scroll').evaluate((el) => { el.scrollTop = el.scrollHeight })
  const last = layer.locator('ne-tli:has(#row-479) ne-tli-i')
  await last.click()
  await page.waitForFunction(() => taskWrites.at(-1).tasks[0].id === 'row-479')
  assert.deepEqual(await page.evaluate(() => taskWrites.at(-1).tasks), [
    { id: 'row-479', index: 479, checked: true },
  ])
  console.log('Reading tasks, queued changes, reload, rollback and switching to edit passed')
}

try {
  await serveApp(page, errors)
  await page.addInitScript(fixture)
  await page.goto(origin)
  await button('编辑').waitFor()
  assert.equal(await heading.textContent(), '出版测试')
  assert.equal(await edit.count(), 0)
  assert.equal(await count('document_info'), 0)
  await button('展开知识库栏').click()
  await button('收起知识库栏').waitFor()
  await button('另一个文档').click()
  await button('展开知识库栏').waitFor()
  await checkDocumentPanels()
  const reads = await count('load_document')
  await press('e')
  await button('更新').waitFor()
  assert.equal(await count('load_document'), reads)
  await title.fill('草稿标题')
  await press('e')
  assert.equal(await title.inputValue(), '草稿标题e')
  await edit.click()
  await page.keyboard.insertText('仅草稿')
  await page.waitForFunction(() => docs[0].draft?.content.includes('仅草稿'))
  assert.equal(await count('publish_document'), 0)
  await button('另一个文档').click()
  await button('出版测试').click()
  await heading.getByText('出版测试').waitFor()
  assert.doesNotMatch(await page.locator('.doc-layer:not([inert])').innerText(), /仅草稿/)
  await page.getByText('有未发布的修改', { exact: true }).waitFor()
  await button('编辑').click()
  assert.equal(await title.inputValue(), '草稿标题e')
  assert.match(await edit.innerText(), /仅草稿/)
  await press('Meta+Shift+e')
  await heading.getByText('出版测试').waitFor()
  await press('e')
  await title.fill('更新成功')
  await page.evaluate(() => { window.holdSave = true })
  await press('Meta+s')
  await page.waitForFunction(() => window.releaseSave)
  await press('Meta+r')
  await page.waitForSelector('.workspace[inert]')
  assert.equal(await count('publish_document'), 0)
  await page.evaluate(() => { window.holdSave = false; releaseSave() })
  await heading.getByText('更新成功').waitFor()
  assert.equal(await count('publish_document'), 1)
  assert.equal(await page.evaluate(() => docs[0].draft), undefined)
  await button('更新成功').waitFor()
  // Leaving an unchanged editor should preserve the published metadata and skip writes.
  await press('e')
  await button('更新').click()
  await heading.getByText('更新成功').waitFor()
  assert.equal(await count('publish_document'), 1)
  console.log('Preview, automatic collapse, editable draft, IME-safe save barrier and update passed')

  await press('Meta+n')
  await button('发布').waitFor()
  await title.fill('首篇草稿')
  await press('Meta+s')
  await page.waitForFunction(() => docs[4].draft?.title === '首篇草稿')
  await button('另一个文档').click()
  await button('首篇草稿').click()
  await button('发布').waitFor()
  await page.evaluate(() => { window.rejectPublish = true })
  await button('发布').click()
  await page.getByText('模拟发布失败').waitFor()
  assert.equal(await title.inputValue(), '首篇草稿')
  await page.evaluate(() => { window.rejectPublish = false })
  await button('发布').click()
  await heading.getByText('首篇草稿').waitFor()
  assert.equal(await page.getByText('模拟发布失败').count(), 0)
  await button('文档信息').click()
  await info.getByText('7.5 KB').waitFor()
  if (previews) await page.screenshot({ path: previews + '/document-info.png' })
  assert.match(await info.innerText(), /2 个/)
  await press('Escape')
  await expectOutline()
  await more()
  await button('打印').click()
  await expectOutline()
  for (const format of ['MD 格式', 'PDF 格式']) {
    await more()
    await button('导出').click()
    await actions.getByRole('button', { name: format, exact: true }).waitFor()
    await checkActionList(true)
    if (previews && format === 'MD 格式') {
      await page.screenshot({ path: previews + '/document-export.png' })
    }
    await button(format).click()
    await checkExportProgress(format === 'MD 格式')
    await expectOutline()
  }
  assert.deepEqual(await page.evaluate(() => calls.filter(([n]) => n === 'export_document').map((x) => x[2])),
    ['print', 'md', 'pdf'])
  await more()
  await button('复制').click()
  await heading.getByText('首篇草稿（副本）').waitFor()
  await expectOutline()
  await more()
  await button('移动').click()
  const move = page.getByRole('dialog', { name: '移动文档' })
  await move.getByRole('combobox').selectOption('2')
  await button('展开 目的地').click()
  await move.getByRole('button', { name: '子目录', exact: true }).click()
  if (previews) await page.screenshot({ path: previews + '/document-move.png' })
  await button('移动到此处').click()
  await move.waitFor({ state: 'hidden' })
  assert.deepEqual(await page.evaluate(() => [docs[5].baseId, docs[5].parentId]), [2, 4])
  await more()
  await button('删除').click()
  await button('移入回收站').click()
  await heading.getByText('更新成功').waitFor()
  assert.equal(await count('trash_document'), 1)
  console.log('First publish, failed publish recovery, info, export progress and cancellation, duplicate, move and trash passed')
  await checkReadingTasks()
  assert.deepEqual(errors, [])
} catch (error) {
  console.error((await page.locator('body').innerText()).slice(-420))
  throw error
} finally {
  await browser.close()
}

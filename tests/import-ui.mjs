// Real Lake and WebKit with an in-memory file picker, channel and note catalogue.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

function installImporter() {
  // Each URL installs a different in-memory library.
  localStorage.setItem('reading-preferences', JSON.stringify({ restoreTabs: false }))
  const callbacks = new Map()
  const books = location.search === '?empty' ? [] : [{ id: 1, name: '原知识库' }]
  if (location.search === '?export') books.push({ id: 7, name: '旅行手记' })
  const result = {
    baseId: 2,
    focusId: 3,
    name: '导入的旅行手记',
    documents: 14,
    groups: 8,
    images: 4,
    attachments: 1,
    reused: 3,
    bytes: 1500000,
    skipped: [],
    missingImages: 0,
    missingAttachments: 0,
    warnings: ['保留了原始网页链接'],
  }
  const emptyResult = {
    ...result,
    focusId: 0,
    groups: 0,
    documents: 0,
    images: 0,
    attachments: 0,
    reused: 0,
    bytes: 0,
    warnings: [],
  }
  const note = (id, title, baseId, parentId = null) => ({
    id,
    title,
    baseId,
    parentId,
    hasChildren: id === 2,
    lastOpenedAt: null,
  })
  const original = note(1, '本地草稿', 1)
  const group = note(2, '行程', 2)
  const children = [note(3, '第一天', 2, 2), note(4, '第二天', 2, 2)]
  const outline = [group, ...children]
  let expandOnOpen = false
  for (let id = 5; id <= 11; id++) {
    const section = note(id, '分组' + id, 2, id === 11 ? 10 : null)
    section.hasChildren = true
    outline.push(section, note(100 + id, '日记' + id, 2, id))
    if (id < 10) outline.push(note(200 + id, '游记' + id, 2, id))
  }
  window.outline = outline.map((doc) => doc.title)
  let callbackId = 0
  window.isTauri = true
  window.calls = []
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' } },
    transformCallback(callback) {
      callbacks.set(++callbackId, callback)
      return callbackId
    },
    unregisterCallback(id) {
      callbacks.delete(id)
    },
    async invoke(command, args = {}) {
      window.calls.push(command)
      switch (command) {
        case 'list_folders':
          return []
        case 'take_opened_folder':
          return null
        case 'plugin:window|set_theme':
        case 'search_preferences':
        case 'reference_changed':
        case 'plugin:window|destroy':
        case 'sync_shortcut_menu':
        case 'mark_opened':
          return
        case 'plugin:event|listen':
          if (args.event === 'tauri://close-requested') {
            window.requestClose = () => callbacks.get(args.handler)({ event: args.event })
          }
          return args.handler
        case 'load_workspace':
          if (args.baseId === 2 || args.focusId === 3) {
            if (window.failOpen) throw new Error('模拟目录读取失败')
            window.focusId = args.focusId
            const initialChildren = expandOnOpen
              ? outline.filter((doc) => doc.parentId !== null)
              : undefined
            expandOnOpen = false
            const focused = children.find((doc) => doc.id === args.focusId)
            return {
              books: [...books],
              baseId: 2,
              docs: focused ? outline.filter((doc) => doc.parentId === null) : [],
              initialChildren,
              // Match IPC, where the same child has a separate ancestor record.
              ancestors: focused ? [{ ...group }, { ...focused }] : [],
              activeId: focused?.id ?? null,
            }
          }
          return {
            books: [...books],
            baseId: books[0]?.id ?? null,
            docs: books.length ? [original] : [],
            ancestors: [],
            activeId: books[0]?.id ?? null,
          }
        case 'list_children':
          return args.parentId === 2 ? children : []
        case 'load_document': {
          let content = '<p><span>正文' + args.id + '</span></p>'
          if (args.id === 3)
            content += '<p>正文段落</p>'.repeat(80) + '<h2>目标章节</h2>' + '<p>正文段落</p>'.repeat(40)
          if (args.id === 4) {
            const link = (path, text) =>
              '<p><a href="https://qimo.invalid/' + path + '"><span>' + text + '</span></a></p>'
            content += link('documents/3#' + encodeURIComponent('目标章节'), '查看第一天')
            content += link('documents/9', '已删文档')
            content += link('attachments/' + 'a'.repeat(64) + '?name=' + encodeURIComponent('旅行单 1.pdf'), '查看附件')
            content += '<p><a href="https://example.invalid/page"><span>普通链接</span></a></p>'
            content += '<p><a href="mailto:qa@example.invalid"><span>邮件链接</span></a></p>'
          }
          return { content, tag: null }
        }
        case 'export_attachment':
          window.exported = args.id
          window.exportedName = args.name
          return
        case 'reference_preview': {
          const match = /\/documents\/(\d+)/.exec(args.href)
          if (!match) throw new Error('Unexpected linked document')
          // A note can disappear between resolving the link and loading it.
          return { target: { id: Number(match[1]) }, draft: true }
        }
        case 'open_url':
          window.external = args.url
          return
        case 'publish_document':
          return
        case 'save_document':
          if (window.failSave) throw new Error('模拟保存失败')
          window.saved = args
          return null
        case 'export_book': {
          const { id, format, layout, onProgress } = args
          window.exportArgs = { id, format, layout }
          window.exportTask = args.taskId
          const deliver = callbacks.get(onProgress.id)
          window.channelReleased = () => !callbacks.has(onProgress.id)
          let index = 0
          window.sendProgress = (done) => deliver({
            index: index++,
            message: { title: '沿河找书店', done, total: 4, images: 5, attachments: 1 },
          })
          return new Promise((resolve, reject) => {
            window.finish = (mode) => {
              deliver({ index, end: true })
              if (mode === 'error') reject('空间不足')
              else if (mode === 'cancel') resolve(null)
              else resolve({ path: '/导出/旅行手记.zip', done: 4, images: 8, attachments: 2 })
              window.finish = undefined
            }
          })
        }
        case 'cancel_export':
          window.cancelledTask = args.taskId
          window.finish('cancel')
          return
        case 'reveal_export':
          return
        case 'import_lakebook': {
          const deliver = callbacks.get(args.onProgress.id)
          window.channelReleased = () => !callbacks.has(args.onProgress.id)
          let index = 0
          window.sendProgress = (done) =>
            deliver({
              index: index++,
              message: {
                stage: '正在下载图片',
                current: '照片' + done + '.jpg',
                name: result.name,
                done,
                total: 4,
                documents: 1,
                images: done,
                attachments: 0,
                bytes: done * 500000,
              },
            })
          return new Promise((resolve, reject) => {
            window.finish = (mode) => {
              // Rust drops the channel on every exit. In the success case the last
              // progress update is still in transit when its end marker arrives.
              deliver({ index: mode === 'success' ? index + 1 : index, end: true })
              if (mode === 'cancel') resolve(null)
              else if (mode === 'error') reject('压缩包已损坏，无法读取目录。')
              else if (mode === 'all-skipped') {
                resolve({
                  ...emptyResult, baseId: null,
                  skipped: Array.from({ length: 121 }, (_, i) => ({
                    title: '表格 ' + (i + 1), reason: '暂不支持独立表格', unsupported: true,
                  })),
                })
              } else {
                books.push({ id: result.baseId, name: result.name })
                expandOnOpen = mode === 'success'
                if (mode === 'large') resolve({ ...result, documents: 99992 })
                else if (mode === 'partial') resolve({
                  ...result,
                  skipped: [
                    { title: '菜单大全', reason: '暂不支持独立表格', unsupported: true },
                    { title: '旅行日志', reason: '文档数据无法解析', unsupported: false },
                  ],
                  missingImages: 2, missingAttachments: 1,
                  warnings: ['《第一天》图片未导入，无法取回资源（HTTP 404）'],
                })
                else resolve(mode === 'empty' ? emptyResult : result)
              }
              window.finish = undefined
            }
          })
        }
        default:
          throw new Error(command)
      }
    },
  }
}

const errors = []
const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 900 } })
page.setDefaultTimeout(7000)
page.on('pageerror', (error) => errors.push(error.message))
const button = (name) => page.getByRole('button', { name, exact: true })
const dialog = page.getByRole('dialog')
const book = page.locator('.library .book')
const title = page.getByRole('textbox', { name: '文档标题' })
const calls = () => page.evaluate(() => window.calls)

async function finish(mode) {
  await page.evaluate((mode) => window.finish(mode), mode)
  assert.equal(await page.evaluate(() => window.channelReleased()), mode !== 'success')
}

async function begin() {
  if (await book.count()) await button('添加知识库').click()
  await button('导入语雀 Lakebook').click()
  await page.waitForFunction(() => !!window.finish)
}

async function checkExport() {
  await page.goto(origin + '?export')
  const open = async (name) => {
    await button('打开知识库 旅行手记').click({ button: 'right' })
    await button('导出').hover()
    await button('导出为' + name).click()
  }
  const submit = async (format, layout) => {
    await dialog.getByRole('button', { name: '选择位置并导出' }).click()
    await page.waitForFunction(() => !!window.finish)
    assert.deepEqual(await page.evaluate(() => window.exportArgs), { id: 7, format, layout })
    assert.ok(await page.evaluate(() => Number.isInteger(window.exportTask)))
  }
  const radio = (name) => dialog.getByRole('radio', { name: new RegExp(name) })
  await page.evaluate(() => { window.failSave = true })
  await title.fill('导出前的草稿')
  await open('文件夹')
  await button('保存失败，重试').waitFor()
  assert.equal(await dialog.count(), 0)
  assert.ok(!(await calls()).includes('export_book'))

  await page.evaluate(() => { window.failSave = false })
  await button('打开知识库 旅行手记').click({ button: 'right' })
  for (let i = 0; i < 4 && !(await button('导出').evaluate((el) => el === document.activeElement)); i++)
    await page.keyboard.press('ArrowDown')
  await page.keyboard.press('ArrowRight')
  await button('导出为文件夹').waitFor()
  await page.keyboard.press('ArrowUp')
  assert.equal(await page.evaluate(() => document.activeElement.textContent), '导出为 PDF')
  await page.keyboard.press('ArrowLeft')
  assert.equal(await page.evaluate(() => document.activeElement.textContent), '导出')
  await page.keyboard.press('ArrowRight')
  await page.keyboard.press('Enter')
  await dialog.getByText('旅行手记').waitFor()
  assert.equal(await page.evaluate(() => window.saved.title), '导出前的草稿')
  assert.equal(await dialog.getByRole('radio').count(), 3)
  assert.ok(await radio('集中存储').isChecked())
  await submit('folder', 'shared')
  await finish('cancel')
  await radio('按目录存储').check()
  await submit('folder', 'directory')
  await finish('error')
  await dialog.getByText('空间不足').waitFor()
  assert.ok(await radio('按目录存储').isChecked())
  await submit('folder', 'directory')
  await page.evaluate(() => window.sendProgress(2))
  await dialog.getByText('沿河找书店').waitFor()
  assert.match(await dialog.innerText(), /2\s*\/\s*4/)
  const progress = dialog.getByRole('progressbar', { name: '导出进度' })
  assert.equal(await progress.evaluate((el) => el.position), 0.5)
  await page.keyboard.press('Escape')
  await button('继续导出').waitFor()
  assert.ok(!(await calls()).includes('cancel_export'))
  await page.evaluate(() => window.sendProgress(3))
  await page.keyboard.press('Escape')
  await dialog.getByText(/3\s*\/\s*4/).waitFor()
  assert.equal(await progress.evaluate((el) => el.position), 0.75)
  await button('取消导出').click()
  await button('停止导出').waitFor()
  assert.ok(!(await calls()).includes('cancel_export'))
  await button('停止导出').click()
  await dialog.waitFor({ state: 'hidden' })
  assert.ok(await page.evaluate(() => window.cancelledTask === window.exportTask))
  assert.ok(await page.evaluate(() => window.channelReleased()))
  assert.equal(await title.inputValue(), '导出前的草稿')

  await open('压缩包')
  await radio('按文档存储').check()
  await submit('zip', 'document')
  await page.evaluate(() => window.sendProgress(3))
  await dialog.getByText('正在导出').waitFor()
  assert.ok(await page.evaluate(() => window.cancelledTask !== window.exportTask))
  await button('关闭导出').click()
  await button('停止导出').waitFor()
  await finish('complete')
  await dialog.getByText('导出完成').waitFor()
  assert.equal(await button('停止导出').count(), 0)
  assert.equal((await calls()).filter((name) => name === 'cancel_export').length, 1)
  assert.match(await dialog.innerText(), /旅行手记\.zip.*4 篇文档.*8 张图片.*2 个附件/s)
  await button('在访达中显示').click()
  assert.ok((await calls()).includes('reveal_export'))
  await dialog.getByRole('button', { name: '完成' }).click()
  assert.equal((await calls()).filter((name) => name === 'load_workspace').length, 1)

  await open(' PDF')
  await dialog.getByText(/逐篇生成 PDF/).waitFor()
  assert.equal(await dialog.getByRole('radio').count(), 0)
  await submit('pdf', 'shared')
  await page.evaluate(() => {
    window.sendProgress(1)
    window.requestClose()
  })
  assert.ok(!(await calls()).includes('plugin:window|destroy'))
  await finish('cancel')
  await page.waitForFunction(() => window.calls.includes('plugin:window|destroy'))
}

try {
  await serveApp(page, errors)
  await page.addInitScript(installImporter)
  await checkExport()
  await page.goto(origin)
  await page.evaluate(() => {
    window.failSave = true
  })
  await title.fill('尚未保存的本地草稿')
  await book.click()
  const items = await page.locator('.popup.books > button').allTextContents()
  assert.deepEqual(items.slice(-4), ['重命名知识库', '导入语雀 Lakebook', '导入文件夹', '删除知识库'])
  await button('导入语雀 Lakebook').click()
  await button('保存失败，重试').waitFor()
  assert.ok(!(await calls()).includes('import_lakebook'))
  await page.evaluate(() => {
    window.failSave = false
  })
  await begin()
  assert.equal(await page.evaluate(() => window.saved.title), '尚未保存的本地草稿')
  await finish('cancel')
  await page.locator('.workspace:not([inert])').waitFor()
  assert.equal(await dialog.count(), 0)
  assert.equal(await title.inputValue(), '尚未保存的本地草稿')
  await begin()
  await finish('error')
  await dialog.getByText('压缩包已损坏，无法读取目录。').waitFor()
  await page.keyboard.press('Escape')
  await dialog.waitFor({ state: 'hidden' })
  assert.equal((await calls()).filter((name) => name === 'load_workspace').length, 1)
  assert.equal((await book.innerText()).trim(), '原知识库')

  await begin()
  await finish('all-skipped')
  await dialog.getByText('没有可导入的文档').waitFor()
  await dialog.getByText('成功 0 篇文档').waitFor()
  await dialog.getByText('失败 0 篇').waitFor()
  await dialog.getByText('跳过 121 项').waitFor()
  const entries = dialog.getByRole('region', { name: '未导入的条目' })
  assert.equal(await entries.getByRole('listitem').count(), 20)
  for (let i = 0; i < 6; i++) await entries.getByRole('button', { name: '下一页' }).click()
  await entries.getByText('表格 121', { exact: true }).waitFor()
  assert.equal(await entries.getByRole('listitem').count(), 1)
  await dialog.getByRole('button', { name: '完成' }).click()
  assert.equal((await calls()).filter((name) => name === 'load_workspace').length, 1)
  assert.equal((await book.innerText()).trim(), '原知识库')

  await begin()
  await page.evaluate(() => window.sendProgress(1))
  await dialog.getByText('照片1.jpg').waitFor()
  await page.evaluate(() => window.sendProgress(2))
  await dialog.getByText('照片2.jpg').waitFor()
  assert.match(await dialog.innerText(), /正在下载图片/)
  assert.match(await dialog.innerText(), /2\s*\/\s*4/)
  assert.match(await dialog.innerText(), /不会上传文档正文/)
  await page.keyboard.press('Escape')
  await page.keyboard.press('Meta+,')
  assert.equal(await dialog.count(), 1)
  assert.ok(await page.locator('.workspace[inert]').count())
  await finish('success')
  await dialog.getByText('导入完成').waitFor()
  await page.evaluate(() => window.sendProgress(3))
  assert.ok(await page.evaluate(() => window.channelReleased()))
  assert.match(await dialog.innerText(), /14 篇文档.*8 个分组.*4 张图片.*1 个附件.*1\.5 MB/s)
  await dialog.getByText('已复用 3 项本地资源').waitFor()
  await dialog.locator('summary').click()
  await dialog.getByText('保留了原始网页链接').waitFor()
  await dialog.getByRole('button', { name: '完成' }).click()
  assert.equal(await page.evaluate(() => window.focusId), 3)
  assert.equal((await book.innerText()).trim(), '导入的旅行手记')
  assert.equal(await title.inputValue(), '第一天')
  const rows = page.locator('.library .document .label')
  assert.deepEqual(await rows.allTextContents(), await page.evaluate(() => window.outline))
  assert.equal(await button('折叠子文档').count(), 8)
  await button('折叠子文档').last().click()
  assert.equal(await rows.count(), 21)
  await button('展开子文档').click()
  assert.equal(await rows.count(), 22)
  assert.ok(!(await calls()).includes('list_children'))
  await title.fill('第一天补记')
  await button('第二天').click()
  await page.locator('.ne-engine:visible').getByText('正文4').waitFor()
  await button('第一天补记').waitFor()
  await button('发布').click()
  const link = (text) => page.locator('.lake-root:visible a').getByText(text, { exact: true })
  await link('查看附件').click()
  assert.equal(await page.evaluate(() => window.exported), 'a'.repeat(64))
  assert.equal(await page.evaluate(() => window.exportedName), '旅行单 1.pdf')
  await link('已删文档').click()
  await page.getByText('链接指向的文档不存在或已移入回收站').waitFor()
  await link('普通链接').evaluate((el) => el.click())
  assert.ok(!(await calls()).includes('open_url'))
  await link('普通链接').click()
  assert.equal(await page.evaluate(() => window.external), 'https://example.invalid/page')
  await link('邮件链接').click()
  assert.equal(await page.evaluate(() => window.external), 'mailto:qa@example.invalid')
  await link('查看第一天').click()
  const heading = page.locator('.ne-engine:visible').getByText('目标章节', { exact: true })
  await heading.waitFor()
  assert.ok((await heading.boundingBox()).y < 250)
  await button('第二天').waitFor()
  assert.ok((await calls()).includes('list_children'))
  assert.equal((await calls()).filter((name) => name === 'open_url').length, 2)
  await book.click()
  await button('原知识库').click()
  await page.locator('.ne-engine:visible').getByText('正文1').waitFor()

  await page.goto(origin + '?empty')
  await begin()
  await page.evaluate(() => {
    window.failOpen = true
  })
  await finish('empty')
  await dialog.getByText(/模拟目录读取失败/).waitFor()
  await page.evaluate(() => {
    window.failOpen = false
  })
  await button('重新打开').click()
  await dialog.getByRole('button', { name: '完成' }).click()
  await page.getByText('这个知识库还没有文档').waitFor()
  assert.equal((await calls()).filter((name) => name === 'import_lakebook').length, 1)
  assert.equal(await page.evaluate(() => window.focusId), null)

  await page.goto(origin + '?empty')
  await begin()
  await finish('partial')
  await dialog.getByText('导入完成').waitFor()
  await dialog.getByText('成功 14 篇文档').waitFor()
  await dialog.getByText('失败 1 篇').waitFor()
  await dialog.getByText('跳过 1 项').waitFor()
  await dialog.getByText('2 张图片、1 个附件未能导入，相关文档的正文已保留。').waitFor()
  await entries.getByText('菜单大全', { exact: true }).waitFor()
  await entries.getByText('暂不支持独立表格').waitFor()
  await entries.getByText('旅行日志', { exact: true }).waitFor()
  await dialog.locator('summary').click()
  await dialog.getByText(/HTTP 404/).waitFor()
  await dialog.getByRole('button', { name: '完成' }).click()
  assert.equal(await page.evaluate(() => window.focusId), 3)

  // A large import only expands the current path and uses the usual child paging.
  await page.goto(origin + '?empty')
  await begin()
  await finish('large')
  await dialog.getByRole('button', { name: '完成' }).click()
  await button('第二天').waitFor()
  assert.equal(await button('折叠子文档').count(), 1)
  assert.equal((await calls()).filter((name) => name === 'list_children').length, 1)

  await page.goto(origin)
  await book.waitFor()
  await begin()
  await page.evaluate(() => window.requestClose())
  assert.ok(!(await calls()).includes('plugin:window|destroy'))
  await finish('cancel')
  await page.waitForFunction(() => window.calls.includes('plugin:window|destroy'))
  assert.deepEqual(errors, [])
  console.log(
    'Book exports, Lakebook import, draft safety, progress, reports and close protection passed',
  )
} catch (error) {
  console.error(errors, await calls(), (await page.locator('body').innerText()).slice(-500))
  throw error
} finally {
  await browser.close()
}

// All documents and icon writes stay in this isolated WebKit context.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

function installBooks() {
  const names = ['技术笔记', '生活手记', '读书摘录', '设计灵感', '旅行地图', '摄影练习', '项目记录', '随笔']
  if (location.search === '?delete') names.length = 2
  const books = names.map((name, i) => ({ name, id: i + 1, hasDocuments: i < 2 }))
  const tree = [
    ['开发环境'],
    ['Mac 常用工具配置', 1],
    ['命令行与终端', 1],
    ['前端开发'],
    ['JavaScript', 4],
    ['异步任务与事件循环', 5],
    ['模块化实践', 5],
    ['TypeScript', 4],
    ['类型收窄与泛型', 8],
    ['CSS 布局', 4],
    ['弹性布局与网格', 10],
    ['深色模式适配', 10],
    ['数据库'],
    ['SQLite 索引与查询计划', 13],
    ['事务与并发', 13],
    ['Rust'],
    ['所有权与借用', 16],
    ['错误处理', 16],
    ['桌面应用开发'],
    ['窗口管理', 19],
    ['WebKit 调试', 19],
    ['版本控制'],
    ['Git 分支管理', 22],
    ['常用命令速查', 22],
  ]
  const notes = tree.map(([title, parentId = null], index) => ({
    id: index + 1,
    title,
    baseId: 1,
    parentId,
    hasChildren: tree.some(([, parent]) => parent === index + 1),
    updatedAt: new Date(new Date().getFullYear(), 8, 26 - index, 13 + index % 7, 20 + index).getTime(),
  }))
  const entry = { ...notes[1], baseId: 2 }
  const batch = (offset = 0) => Array.from({ length: 80 }, (_, index) => ({
    ...entry,
    id: 1000 + offset + index,
    parentId: null,
    hasChildren: offset + index === 0,
    title: '生活记录 ' + (offset + index + 1),
  }))
  window.calls = []
  window.bookWrites = []
  window.__TAURI_INTERNALS__ = {
    async invoke(command, args) {
      window.calls.push(command)
      const baseId = args?.baseId ?? books[0]?.id ?? null
      const key = 'test.icon.' + baseId
      switch (command) {
        case 'load_workspace':
          return {
            books: books.map((book) => ({
              ...book,
              hasIcon: !!localStorage.getItem('test.icon.' + book.id),
            })),
            baseId,
            activeId: baseId === 2 ? 1000 : baseId === 1 ? 6 : null,
            docs: baseId === 2 ? batch() : baseId === 1 ? notes.filter((item) => !item.parentId) : [],
            initialChildren: baseId === 1 ? notes.filter((item) => item.parentId) : undefined,
            ancestors: [],
          }
        case 'book_overview':
          if (!args.baseId) {
            window.cancelled = true
            return null
          }
          if (window.hold) return new Promise(() => {})
          return { documents: baseId === 1 ? notes.length : baseId === 2 ? 100000 : 0,
            characters: baseId === 1 ? 45678 : 0, updatedAt: notes[0].updatedAt }
        case 'list_children':
          if (args.parentId === 1000) {
            await new Promise((resolve) => { window.releasePage = resolve })
            return [{ ...entry, id: 200001, parentId: 1000, hasChildren: true, title: '照片整理' }]
          }
          if (args.parentId === 200001)
            return [{ ...entry, id: 200002, parentId: 200001, title: '旅行相册' }]
          return batch(args.afterId - 999)
        case 'load_document':
          return { content: '', tag: null }
        case 'mark_opened':
          return
        case 'save_document':
          if (window.fail) throw new Error('模拟保存失败')
          window.saved = args
          return
        case 'rename_book':
          window.bookWrites.push([command, args])
          books.find((book) => book.id === args.id).name = args.name
          return
        case 'cleanup_unused_media':
          window.cleanups = (window.cleanups || 0) + 1
          return 3
        case 'delete_book': {
          window.bookWrites.push([command, args])
          const index = books.findIndex((book) => book.id === args.id)
          if (index < 0) throw new Error('知识库不存在')
          books.splice(index, 1)
          return
        }
        case 'get_book_icon':
          return localStorage.getItem(key)
        case 'set_book_icon':
          if (window.fail) throw new Error('模拟保存失败')
          if (args.png) localStorage.setItem(key, args.png)
          else localStorage.removeItem(key)
          return
        default:
          throw new Error(command)
      }
    },
  }
}

const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1450, height: 920 } })
const errors = []
page.on('pageerror', (error) => errors.push(error.message))
page.setDefaultTimeout(5000)
const button = (name) => page.getByRole('button', { name, exact: true })
const title = page.locator('input.page-title:visible')
const sidebar = page.locator('.tree')
const list = page.locator('.catalog')
const leftToggle = page.locator('.directory .tree-toggle')
const rightToggle = page.locator('.catalog-heading button')
const home = page.locator('.book-home')
const image = home.locator('.book-icon img')
const dialog = page.locator('.book-icon-dialog')
const shelfMenu = page.locator('.shelf-menu')
const manageItems = ['批量管理', '重命名知识库', '导出', '删除知识库']
const previews = process.env.QIMO_PREVIEWS

async function preview(name) {
  if (!previews) return
  await page.mouse.move(3, 3)
  await page.evaluate(() => document.fonts.ready)
  await page.screenshot({ path: previews + '/' + name + '.png' })
}

async function checkTreeToggle(toggle, rows, otherRows) {
  assert.equal(await toggle.getAttribute('aria-label'), '收起全部')
  const collapseIcon = await toggle.locator('svg').innerHTML()
  await toggle.click()
  assert.equal(await toggle.getAttribute('aria-label'), '展开全部')
  assert.notEqual(await toggle.locator('svg').innerHTML(), collapseIcon)
  assert.equal(await rows.count(), 6)
  assert.equal(await otherRows.count(), 24)
  if (toggle === leftToggle) await preview('books-light')

  await toggle.click()
  assert.equal(await toggle.getAttribute('aria-label'), '收起全部')
  assert.equal(await toggle.locator('svg').innerHTML(), collapseIcon)
  assert.equal(await rows.count(), 24)
  assert.equal(await otherRows.count(), 24)
}

async function checkBookHint(name) {
  const entry = button('打开知识库 ' + name)
  const label = entry.locator('.label')
  assert.ok(await label.isHidden())
  await entry.hover()
  assert.ok(await label.isVisible())
  assert.equal(await label.innerText(), name)
  const item = await entry.boundingBox()
  const hint = await label.boundingBox()
  assert.ok(hint.x >= item.x + item.width)
  assert.ok(Math.abs(hint.y + hint.height / 2 - item.y - item.height / 2) < 1)
  // A tooltip can have a valid bounding box but still be clipped by the scrollable list.
  assert.ok(await label.evaluate((el) => new Promise((resolve) => {
    const observer = new IntersectionObserver(([entry]) => {
      observer.disconnect()
      resolve(entry.intersectionRatio > 0.99 && el.scrollWidth <= el.clientWidth)
    })
    observer.observe(el)
  })))
  if (previews) await page.screenshot({ path: previews + '/book-hint-' + name + '.png' })
  await page.mouse.move(3, 3)
  assert.ok(await label.isHidden())
}

async function checkShelfMenus() {
  const add = button('添加知识库')
  await add.click()
  await shelfMenu.waitFor()
  assert.deepEqual(await shelfMenu.locator('button').allTextContents(), ['新建知识库', '导入语雀 Lakebook', '导入文件夹'])
  await preview('shelf-add')
  await page.keyboard.press('Escape')
  await shelfMenu.waitFor({ state: 'hidden' })

  await add.click()
  await shelfMenu.getByText('新建知识库').click()
  assert.equal(await page.locator('.confirm h3').innerText(), '新建知识库')
  await button('取消').click()

  const entry = page.locator('.shelf-entry').filter({ hasText: '读书摘录' })
  await entry.hover()
  const more = entry.locator('.shelf-more')
  await more.waitFor()
  await page.waitForFunction((el) => getComputedStyle(el).opacity === '1', await more.elementHandle())
  await more.click()
  await shelfMenu.waitFor()
  assert.deepEqual(await shelfMenu.locator('button').allTextContents(), manageItems)
  await preview('shelf-manage')
  await button('导出').hover()
  const options = page.getByRole('group', { name: '导出格式' })
  await options.waitFor()
  assert.deepEqual(await options.locator('button').allTextContents(),
    ['导出为文件夹', '导出为压缩包', '导出为 PDF'])
  if (previews) await page.screenshot({ path: previews + '/shelf-export.png' })
  await button('导出为压缩包').click()
  await page.getByRole('dialog').getByText('读书摘录').waitFor()
  await preview('export-zip')
  await button('取消').click()
  await entry.hover()
  await more.click()
  await home.locator('h1').click()
  await shelfMenu.waitFor({ state: 'hidden' })

  await button('打开知识库 技术笔记').click({ button: 'right' })
  await shelfMenu.getByText('删除知识库').click()
  await checkWarning('技术笔记')
  await button('取消').click()
  assert.deepEqual(await page.evaluate(() => window.bookWrites), [])
  await shelfMenu.waitFor({ state: 'hidden' })
}

async function checkWarning(name) {
  const text = await page.locator('.confirm p').innerText()
  for (const word of [name, '文档', '草稿', '回收站', '图片', '附件']) {
    assert.ok(text.includes(word), text)
  }
  assert.match(text, /无法恢复|不可恢复|不能恢复|不可撤销/)
  assert.ok(await button('取消').evaluate((el) => el === document.activeElement))
}

async function checkDeleteBooks() {
  await page.goto(origin + '/?delete')
  await title.waitFor()
  await page.locator('.tree-heading .book').click()
  await page.locator('.popup.books').getByText('删除知识库').click()
  await checkWarning('技术笔记')
  await page.locator('.confirm .destructive').click()
  await button('打开知识库 技术笔记').waitFor({ state: 'detached' })
  const last = button('打开知识库 生活手记')
  assert.equal(await last.getAttribute('aria-current'), 'true')
  await last.click({ button: 'right' })
  await shelfMenu.getByText('删除知识库').click()
  await checkWarning('生活手记')
  await page.locator('.confirm .destructive').click()
  await page.getByText('欢迎使用栖墨').waitFor()
  assert.deepEqual(await page.evaluate(() => window.bookWrites), [
    ['delete_book', { id: 1 }],
    ['delete_book', { id: 2 }],
  ])
}

async function checkOtherBook() {
  // Managing a different book must not navigate away from the editor.
  const writes = () => page.evaluate(() => window.bookWrites)
  const visits = () => page.evaluate(() => window.calls.filter((x) => x === 'load_document' || x === 'mark_opened'))
  const before = await visits()
  const original = await title.inputValue()
  await button('打开知识库 读书摘录').click({ button: 'right' })
  await shelfMenu.waitFor()
  assert.deepEqual(await shelfMenu.locator('button').allTextContents(), manageItems)
  await shelfMenu.getByText('重命名知识库').click()
  const name = page.locator('.confirm input')
  assert.equal(await name.inputValue(), '读书摘录')
  await name.fill('阅读摘抄')
  await button('确定').click()
  const renamed = button('打开知识库 阅读摘抄')
  await renamed.waitFor()
  const rename = ['rename_book', { id: 3, name: '阅读摘抄' }]
  assert.deepEqual(await writes(), [rename])

  const entry = page.locator('.shelf-entry').filter({ hasText: '阅读摘抄' })
  await entry.hover()
  await entry.locator('.shelf-more').click()
  await shelfMenu.getByText('删除知识库').click()
  assert.match(await page.locator('.confirm p').innerText(), /阅读摘抄/)
  await button('取消').click()
  assert.deepEqual(await writes(), [rename])
  await renamed.click({ button: 'right' })
  await shelfMenu.getByText('删除知识库').click()
  await page.locator('.confirm .destructive').click()
  await renamed.waitFor({ state: 'detached' })
  assert.deepEqual(await writes(), [rename, ['delete_book', { id: 3 }]])
  const populated = button('打开知识库 生活手记')
  await populated.click({ button: 'right' })
  await shelfMenu.getByText('删除知识库').click()
  await checkWarning('生活手记')
  await page.locator('.confirm .destructive').click()
  await populated.waitFor({ state: 'detached' })
  assert.deepEqual((await writes()).at(-1), ['delete_book', { id: 2 }])
  assert.equal(await title.inputValue(), original)
  assert.equal(await button('打开知识库 技术笔记').getAttribute('aria-current'), 'true')
  assert.deepEqual(await visits(), before)
}

try {
  await serveApp(page, errors)
  await page.addInitScript(installBooks)
  await page.goto(origin)
  await title.waitFor()
  await button('知识库首页').click()
  await home.getByText('45,678 字').waitFor()
  assert.equal(await home.locator('.book-icon').getAttribute('data-initial'), '技')
  assert.deepEqual(await list.locator('.catalog-link span').allTextContents(),
    await page.locator('.tree .document .label').allTextContents())
  assert.equal(await list.locator('time').count(), 24)
  assert.equal(await title.count(), 0)
  await checkShelfMenus()

  await button('打开设置').click()
  const cleanup = page.locator('.settings').getByRole('button', { name: '清理未引用资源' })
  await cleanup.click()
  await page.locator('.confirm').getByText('取消').click()
  assert.equal(await page.evaluate(() => window.cleanups), undefined)
  await cleanup.click()
  await page.locator('.confirm .destructive').click()
  await page.waitForFunction(() => window.cleanups === 1)
  await page.locator('.modal [aria-label="关闭"]').click()

  const leftRows = sidebar.locator('.document')
  const rightRows = list.locator('.catalog-link')
  await checkTreeToggle(leftToggle, leftRows, rightRows)
  await checkTreeToggle(rightToggle, rightRows, leftRows)

  const leftBranch = sidebar
    .locator('.row')
    .filter({ hasText: '前端开发' })
    .locator('.arrow')
  const rightBranch = list
    .locator('.catalog-row')
    .filter({ hasText: '前端开发' })
    .locator('.catalog-arrow')
  for (const [branch, current, other] of [
    [leftBranch, sidebar, list],
    [rightBranch, list, sidebar],
  ]) {
    const openIcon = await branch.locator('svg').innerHTML()
    await branch.click()
    assert.equal(await branch.getAttribute('aria-expanded'), 'false')
    assert.notEqual(await branch.locator('svg').innerHTML(), openIcon)
    assert.equal(await current.getByText('JavaScript').count(), 0)
    assert.equal(await other.getByText('JavaScript').count(), 1)

    await branch.click()
    assert.equal(await branch.getAttribute('aria-expanded'), 'true')
    assert.equal(await branch.locator('svg').innerHTML(), openIcon)
    assert.equal(await current.getByText('JavaScript').count(), 1)
  }

  await rightBranch.click()
  await page.locator('.doc-tab').click()
  assert.equal(await title.inputValue(), '异步任务与事件循环')
  const scans = () => page.evaluate(() => window.calls.filter((x) => x === 'book_overview').length)
  await button('知识库首页').click()
  await home.getByText('45,678 字').waitFor()
  assert.equal(await scans(), 1)
  assert.equal(await rightBranch.getAttribute('aria-expanded'), 'false')
  assert.equal(await leftBranch.getAttribute('aria-expanded'), 'true')
  await rightBranch.click()
  await page.locator('.doc-tab').click()
  await checkOtherBook()
  await title.fill('按键与事件循环')
  await page.evaluate(() => { window.fail = true })
  await button('查看知识库首页').click()
  await page.locator('.save.failed').waitFor()
  assert.equal(await home.count(), 0)
  await page.evaluate(() => { window.fail = false })
  await button('打开知识库 技术笔记').click()
  await list.getByText('按键与事件循环').waitFor()
  assert.equal(await page.evaluate(() => window.saved.title), '按键与事件循环')
  assert.equal(await scans(), 2)
  await button('关闭提示').click()
  await button('更换知识库图标').click()
  await dialog.locator('input').setInputFiles('tests/fixtures/note-512.png')
  await dialog.locator('img').evaluate((img) => img.decode())
  await preview('books-icon')
  await page.evaluate(() => { window.fail = true })
  await button('保存').click()
  await dialog.getByRole('alert').waitFor()
  await page.evaluate(() => { window.fail = false })
  await button('保存').click()
  await image.evaluate((img) => img.decode())
  assert.equal(await image.evaluate((img) => img.naturalWidth), 128)
  await page.waitForFunction(() => document.querySelectorAll('.book-icon img').length === 4)
  assert.equal(await page.evaluate(() => window.calls.filter((x) => x === 'get_book_icon').length), 1)
  await page.reload()
  await button('知识库首页').click()
  await image.evaluate((img) => img.decode())
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'dark')
  await preview('books-dark')
  await button('收起知识库栏').click()
  await checkBookHint('技术笔记')
  await button('展开知识库栏').click()
  assert.ok(await button('打开知识库 技术笔记').locator('.label').isVisible())
  await page.setViewportSize({ width: 780, height: 540 })
  await preview('books-small')
  await checkBookHint('随笔')
  assert.ok(await home.evaluate((el) => el.scrollWidth <= el.clientWidth))
  await button('打开知识库 技术笔记').click({ button: 'right' })
  await shelfMenu.waitFor()
  assert.deepEqual(await shelfMenu.locator('button').allTextContents(), manageItems)
  assert.ok(await shelfMenu.evaluate((el) => el.getBoundingClientRect().right <= innerWidth))
  await preview('shelf-small')
  await button('导出').click()
  await button('导出为 PDF').click()
  await page.getByRole('dialog').getByText('技术笔记').waitFor()
  await preview('export-pdf')
  await page.keyboard.press('Escape')
  await button('打开知识库 技术笔记').click({ button: 'right' })
  await shelfMenu.getByText('重命名知识库').click()
  assert.equal(await page.locator('.confirm input').inputValue(), '技术笔记')
  await button('取消').click()
  await shelfMenu.waitFor({ state: 'hidden' })
  await button('设置知识库图标').click()
  await button('恢复默认').click()
  await button('取消').click()
  await image.waitFor()
  await button('设置知识库图标').click()
  await button('恢复默认').click()
  await button('保存').click()
  await home.locator('[data-initial="技"]').waitFor()
  assert.equal(await page.evaluate(() => localStorage.getItem('test.icon.1')), null)
  await button('重命名知识库').click()
  await page.locator('.confirm input').fill('👩‍💻 开发手记')
  await button('确定').click()
  await home.locator('[data-initial="👩‍💻"]').waitFor()
  await list.getByText('类型收窄与泛型').click()
  await title.waitFor()
  assert.equal(await title.inputValue(), '类型收窄与泛型')
  await preview('books-small-doc')
  const reads = () => page.evaluate(() => window.calls.filter((x) => x === 'load_document').length)
  const before = await reads()
  await button('打开知识库 生活手记').click()
  await home.getByText('100,000 篇文档').waitFor()
  assert.equal(await reads(), before)

  // Collapsing during a pending read must never open the branch again.
  await rightToggle.click()
  await page.waitForFunction(() => !!window.releasePage)
  await rightToggle.click()
  await page.evaluate(() => window.releasePage())
  assert.equal(await rightToggle.getAttribute('aria-label'), '展开全部')
  assert.equal(await list.getByText('照片整理').count(), 0)

  // Open both levels on only one side and reuse the same two reads on the other.
  await rightToggle.click()
  await list.getByText('旅行相册').waitFor()
  assert.equal(await sidebar.getByText('照片整理').count(), 0)
  assert.equal(await leftToggle.getAttribute('aria-label'), '展开全部')
  await leftToggle.click()
  await sidebar.getByText('旅行相册').waitFor()
  assert.equal(await page.evaluate(() => window.calls.filter((x) => x === 'list_children').length), 2)

  await list.getByText('旅行相册').click()
  await title.fill('海边相册')
  await sidebar.getByText('生活记录 2', { exact: true }).click()
  await page.waitForFunction(() => window.saved?.title === '海边相册')
  await button('知识库首页').click()
  await list.getByText('海边相册').waitFor()
  await sidebar.getByText('海边相册').waitFor()
  await rightToggle.click()
  assert.equal(await list.getByText('照片整理').count(), 0)
  assert.equal(await sidebar.getByText('海边相册').count(), 1)

  await list.evaluate((el) => { el.scrollTop = el.scrollHeight })
  await list.getByText('生活记录 81', { exact: true }).waitFor()
  assert.ok(await list.locator('.catalog-row').count() < 40)
  const offset = await list.evaluate((el) => el.scrollTop)
  await list.getByText('生活记录 81', { exact: true }).click()
  await title.waitFor()
  await button('知识库首页').click()
  await list.getByText('生活记录 81', { exact: true }).waitFor()
  assert.ok((await list.evaluate((el) => el.scrollTop)) >= offset)
  await page.evaluate(() => { window.hold = true })
  await button('打开知识库 读书摘录').click()
  await home.locator('.catalog-empty').waitFor()
  await home.getByText('正在统计…').waitFor()
  await page.evaluate(() => { window.hold = false })
  await button('打开知识库 生活手记').click()
  await home.getByText('100,000 篇文档').waitFor()
  assert.equal(await page.evaluate(() => window.cancelled), true)
  await checkDeleteBooks()
  assert.deepEqual(errors, [])
  console.log('Book menus, independent trees, shared document edits, virtual catalog, save guard and icons passed')
} catch (error) {
  console.error(errors, (await page.locator('body').innerText()).slice(-400))
  await preview('books-error')
  throw error
} finally {
  await browser.close()
}

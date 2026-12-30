// Browser-level workflows with isolated IPC state. Real SQLite runs in native.mjs.
import { webkit } from 'playwright'
import assert from 'node:assert/strict'
import { join } from 'node:path'
import { mkdir } from 'node:fs/promises'

const origin = 'http://qimo.test'
const browser = await webkit.launch({ headless: true })
const errors = []
const page = await browser.newPage({ viewport: { width: 1220, height: 810 }, colorScheme: 'light' })
page.setDefaultTimeout(5000)
page.on('pageerror', (e) => errors.push(e.message))
await page.route('**/*', (route) => {
  const url = new URL(route.request().url())
  if (url.origin !== origin) {
    errors.push('Unexpected network request: ' + url.origin)
    return route.abort()
  }
  return route.fulfill({ path: join('dist', url.pathname === '/' ? 'index.html' : url.pathname) })
})

const out = process.env.QIMO_PREVIEWS
async function screenshot(name) {
  if (!out) return
  await mkdir(out, { recursive: true })
  await page.mouse.move(5, 5)
  await page.evaluate(() => document.fonts.ready)
  await page.screenshot({ path: join(out, name + '.png') })
}

await page.addInitScript(() => {
  const titles = [
    '写作计划',
    '采访提纲',
    '文章结构与素材',
    '田野笔记',
    '旧城里的书店',
    '城市漫步',
    '阅读记录',
    '灵感收集',
    '每周回顾',
    '项目归档',
  ]
  const books = [
    { id: 1, name: '创作手记' },
    { id: 2, name: '工作笔记' },
  ]
  const saved = new Map()
  const example = () => {
    const el = document.createElement('div')
    document.body.append(el)
    const editor = window.Doc.createOpenEditor(el, {})
    editor.setDocument(
      'text/html',
      '<p>沿着街巷走一遍，记下书店、摊位和熟悉的声音。这一篇从清晨的市场写起。</p><h2>一、清晨的街区</h2><p>六点半，第一班公交车开过桥。路旁的早餐铺支起了棚子，书店的卷帘门还紧闭着。</p><blockquote>把镜头留给日常的细节，让街区里的人讲自己的故事。</blockquote><h2>二、走访路线</h2><ul><li>从东桥出发，沿河岸步行到菜市场</li><li>在旧书店停留，记录店主整理书架的过程</li><li>走过石板路，回到街角的咖啡馆</li></ul><h2>三、整理素材</h2><p>按时间顺序整理录音和照片，补充一张手绘路线图。</p>',
    )
    const content = editor.getDocument('text/lake', { includeMeta: true })
    editor.destroy()
    el.remove()
    return content
  }
  const doc = (id, parentId = null, baseId = 1) => ({
    id,
    parentId,
    baseId,
    hasChildren: id === 1 || id === 99999,
    title: saved.get(id)?.title || (id === 100001 ? '山野观察录' : titles[id - 1] || '手记 ' + id),
    lastOpenedAt: Date.now(),
  })
  const roots = (after) => Array.from({ length: 80 }, (_, i) => doc(after + i + 1))
  const deep = () => doc(100001, 99999, 2)
  window.calls = []
  window.saved = saved
  window.__TAURI_INTERNALS__ = {
    async invoke(name, args = {}) {
      window.calls.push([name, args])
      switch (name) {
        case 'load_workspace':
          if (location.search === '?new')
            return { books: [], docs: [], activeId: null, baseId: null, ancestors: [] }
          if (args.focusId === 100001)
            return {
              books,
              docs: roots(0).map((d) => ({ ...d, baseId: 2 })),
              activeId: 100001,
              baseId: 2,
              ancestors: [doc(99999, null, 2), deep()],
            }
          return {
            books,
            baseId: 1,
            docs: roots(0),
            activeId: args.focusId || 1,
            ancestors: [doc(args.focusId || 1)],
          }
        case 'list_children':
          if (args.parentId === 1) return [doc(200001, 1), doc(200002, 1)]
          if (args.parentId === 99999)
            return Array.from({ length: 80 }, (_, i) => doc(300001 + i, 99999, 2))
          return roots(args.afterId)
        case 'load_document':
          if (window.slowRead) await new Promise((resolve) => setTimeout(resolve, 150))
          if (args.id === 1 && !saved.has(1)) saved.set(1, { content: example() })
          return { content: saved.get(args.id)?.content || '', tag: null }
        case 'mark_opened':
          return
        case 'save_document':
          if (window.writeError) throw new Error('模拟磁盘已满')
          if (window.delay) await new Promise((resolve) => setTimeout(resolve, 200))
          saved.set(args.id, args)
          return
        case 'search_documents':
          if (args.query === '不存在') return []
          return [
            {
              ...deep(),
              path: '工作笔记 / 手记 99999',
              snippet: '城市记录中有关山野的片段。<script>test</script>',
            },
          ]
        case 'recent_documents':
          return roots(args.offset)
            .slice(0, args.offset ? 4 : 30)
            .map((d) => ({ ...d, path: '创作手记', snippet: '' }))
        case 'trash_documents':
          return [{ ...doc(40), path: '创作手记', snippet: '' }]
        case 'branch_size':
          return 5
        case 'move_book':
        case 'move_document':
          return
        case 'restore_document':
          return true
        case 'rename_document':
          saved.set(args.id, { ...saved.get(args.id), title: args.title })
          return
        default:
          throw new Error('Unsupported IPC ' + name)
      }
    },
  }
})
const button = (name) => page.getByRole('button', { name, exact: true })
const title = page.locator('input.page-title:visible')
const docButton = (id) => page.locator('.library .document').filter({ hasText: id })
const escape = () => page.keyboard.press('Escape')
const dragRow = (from, to, position) =>
  page.locator('.tree').evaluate(
    (el, [from, to, position]) => {
      const dataTransfer = new DataTransfer()
      const rows = el.querySelectorAll('.row')
      const rect = rows[to].getBoundingClientRect()
      const event = (type) =>
        new DragEvent(type, {
          bubbles: true,
          cancelable: true,
          clientY: rect.top + rect.height * position,
          dataTransfer,
        })
      rows[from].dispatchEvent(event('dragstart'))
      const accepted = !rows[to].dispatchEvent(event('dragover'))
      if (accepted) rows[to].dispatchEvent(event('drop'))
      rows[from].dispatchEvent(event('dragend'))
      return accepted
    },
    [from, to, position],
  )
try {
  await page.goto(origin + '/?new')
  await page.locator('.start').waitFor()
  assert.equal(await page.title(), '栖墨')
  assert.equal(await page.locator('.start h1').innerText(), '欢迎使用栖墨')
  await page.locator('.start img.symbol').evaluate((img) => img.decode())
  await screenshot('start')
  await button('从备份恢复').click()
  await page.locator('.confirm p').waitFor()
  await escape()
  await page.goto(origin)
  await page.locator('.ne-ui-toolbar').first().waitFor()
  await button('切换大纲').click()
  await page.locator('.outline button').first().waitFor()
  await page.locator('.brand img').evaluate((img) => img.decode())
  assert.equal(await page.locator('.tree-heading .book-icon').getAttribute('data-initial'), '创')
  await screenshot('workspace')
  await button('打开设置').click()
  await button('深色').click()
  await escape()
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'dark')
  await screenshot('dark')
  await page.reload()
  await title.waitFor()
  assert.equal(await page.locator('html').getAttribute('data-theme'), 'dark')
  await button('打开设置').click()
  await button('跟随系统').click()
  await escape()
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'dark')
  await page.emulateMedia({ colorScheme: 'light' })
  await page.waitForFunction(() => document.documentElement.dataset.theme === 'light')
  await page.locator('.book').click()
  await page.locator('.book-row').first().getByTitle('下移').click()
  await page.waitForFunction(() =>
    document.querySelector('.book-row')?.textContent.includes('工作笔记'),
  )
  await escape()
  assert.equal(await dragRow(2, 1, 0.1), true)
  await page.waitForFunction(() => window.calls.some(([name]) => name === 'move_document'))
  assert.deepEqual(
    await page.evaluate(() => window.calls.find(([name]) => name === 'move_document')[1]),
    { id: 3, parentId: null, beforeId: 2 },
  )
  await button('展开子文档').click()
  await docButton('手记 200001').waitFor()
  assert.equal(await dragRow(0, 0, 0.5), false)
  assert.equal(await dragRow(0, 2, 0.5), false)
  await button('更多操作 手记 200001').click()
  await button('重命名').click()
  await page.locator('.confirm input').fill('改名的子文档')
  await button('确定').click()
  await docButton('改名的子文档').waitFor()
  await button('折叠子文档').click()
  assert.equal(await docButton('改名的子文档').count(), 0)
  await button('展开子文档').click()
  await docButton('改名的子文档').waitFor()
  assert.equal(await dragRow(1, 2, 0.9), true)
  await page.waitForFunction(
    () => window.calls.filter(([name]) => name === 'move_document').length === 2,
  )
  assert.deepEqual(
    await page.evaluate(() => window.calls.filter(([name]) => name === 'move_document').at(-1)[1]),
    { id: 200001, parentId: 1, afterId: 200002 },
  )
  await title.fill('记录标题')
  await page.evaluate(() => {
    window.writeError = true
  })
  await docButton('采访提纲').click()
  await page.locator('.save.failed').waitFor()
  assert.equal(await title.inputValue(), '记录标题')
  await page.evaluate(() => {
    window.writeError = false
    window.delay = true
  })
  await page.locator('.save').click()
  await title.fill('写入期间继续输入')
  await docButton('采访提纲').click()
  await page.waitForFunction(
    () => document.querySelector('.doc-layer:not([inert]) .page-title')?.value === '采访提纲',
  )
  assert.equal(await page.evaluate(() => saved.get(1).title), '写入期间继续输入')
  assert.ok(await page.evaluate(() => saved.get(1).plainText.includes('手绘路线图')))
  await page.evaluate(() => {
    window.slowRead = true
  })
  await docButton('文章结构与素材').click()
  await title.evaluate((input) => {
    input.value = '读取其他文档时才完成的选词'
    input.dispatchEvent(new Event('input', { bubbles: true }))
  })
  await docButton('田野笔记').click()
  await docButton('旧城里的书店').click()
  await page.waitForFunction(
    () => document.querySelector('.doc-layer:not([inert]) .page-title')?.value === '旧城里的书店',
  )
  assert.equal(await page.evaluate(() => saved.get(2).title), '读取其他文档时才完成的选词')
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter(([name]) => name === 'mark_opened')
        .map(([, args]) => args.id)
        .slice(-2),
    ),
    [2, 5],
  )
  await page.evaluate(() => {
    window.slowRead = false
  })
  await page.locator('.tree').evaluate((el) => {
    el.scrollTop = el.scrollHeight
  })
  await page.waitForFunction(() =>
    window.calls.some(([name, args]) => name === 'list_children' && args.afterId === 80),
  )
  await docButton('手记 81').waitFor()
  assert.ok((await page.locator('.tree .row').count()) < 45)
  await page.locator('.tree').evaluate((el) => {
    el.scrollTop = 0
  })
  await page.locator('.tree .more').first().click()
  await button('移入回收站').click()
  assert.match(await page.locator('.confirm p').textContent(), /4 篇子文档/)
  await escape()
  await button('最近访问').click()
  await button('下一页').click()
  await page.locator('.modal .entry').first().waitFor()
  assert.equal(await page.locator('.modal .entry').count(), 4)
  await escape()
  await button('回收站').click()
  await button('彻底删除').click()
  assert.match(await page.locator('.confirm p').textContent(), /永久删除/)
  await escape()
  await button('恢复').click()
  await page.getByText('原父文档不可用', { exact: false }).waitFor()
  await page.keyboard.press('Meta+k')
  const search = page.locator('.modal input')
  await search.fill('山野')
  await page.locator('.modal .entry').waitFor()
  assert.equal(await page.locator('.snippet mark').textContent(), '山野')
  assert.equal(await page.locator('.snippet script').count(), 0)
  await search.press('Enter')
  await page.waitForFunction(
    () => document.querySelector('.doc-layer:not([inert]) .page-title')?.value === '山野观察录',
  )
  await docButton('山野观察录').waitFor()
  await title.fill('重命名后的文档')
  await docButton('手记 300080').click()
  await docButton('重命名后的文档').waitFor()
  assert.deepEqual(errors, [])
  console.log(
    'Start, themes, recovery, bounded tree, pagination, dirty retry, serial saves and deep search passed',
  )
} catch (error) {
  console.error((await page.locator('body').innerText()).slice(-400), errors)
  await screenshot('error')
  throw error
} finally {
  await browser.close()
}

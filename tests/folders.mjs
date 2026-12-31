// Synthetic filesystem and IPC. The separate --folders native test exercises
// Finder delivery, FSEvents, the actual SQLite importer and WKWebView.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

function install() {
  // Restore just the folder here. Saved tabs have their own edit-mode state.
  localStorage.setItem('reading-preferences', JSON.stringify({ restoreTabs: false }))
  const root = { id: 'root', name: '手记', path: '/fixture/手记' }
  const callbacks = new Map()
  const listeners = new Map()
  const files = { '子目录/第一篇.md': '初始内容', '第二篇.md': '第二篇正文' }
  let registered = localStorage.getItem('currentFolder') === root.id
  window.isTauri = true
  window.writes = []
  window.projections = 0
  window.pages = []
  window.changes = (text) => {
    files['子目录/第一篇.md'] = text
    callbacks.get(listeners.get('folder-changed'))({
      payload: { id: root.id, paths: ['子目录/第一篇.md'] },
    })
  }
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' } },
    transformCallback(callback) {
      const id = callbacks.size + 1
      callbacks.set(id, callback)
      return id
    },
    unregisterCallback: (id) => callbacks.delete(id),
    async invoke(name, args) {
      switch (name) {
        case 'plugin:event|listen':
          listeners.set(args.event, args.handler)
          return args.handler
        case 'plugin:window|set_theme':
        case 'search_preferences':
        case 'reference_changed':
        case 'sync_shortcut_menu':
        case 'watch_folder':
          return
        case 'load_workspace':
          return { books: [], baseId: null, activeId: null, docs: [], ancestors: [] }
        case 'take_opened_folder':
          return null
        case 'list_folders':
          return registered ? [root] : []
        case 'pick_folder':
          registered = true
          return root
        case 'list_folder': {
          window.pages.push([args.path, args.offset])
          if (args.path) {
            if (args.path !== '子目录') throw new Error('Unexpected recursive listing')
            const entries = files['子目录/第一篇.md'] == null
              ? [] : [{ name: '第一篇.md', directory: false }]
            return { entries, total: entries.length }
          }
          const nameAt = (i) => i === 0 ? '子目录' : i === 1 ? '第二篇.md' : '笔记' + i + '.md'
          const entries = Array.from({ length: 500 }, (_, n) => ({
            name: nameAt(n + args.offset), directory: n + args.offset === 0,
          }))
          return { entries, total: 100000 }
        }
        case 'read_markdown': {
          const text = files[args.path]
          if (text == null) throw 'MISSING: 已删除'
          return { text: text === args.knownRevision ? null : text, revision: text }
        }
        case 'batch_reveal':
          window.revealed = args
          return
        case 'reference_preview':
          if (!args.href.startsWith('../第二篇.md#')) throw new Error('Unexpected linked file')
          return { target: { folderId: root.id, path: '第二篇.md' }, draft: false }
        case 'render_markdown':
          if (args.text === '图集') {
            const photo = '<img width="64" data-src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==">'
            return '<h1>图集</h1>' + photo + '<img data-src="https://example.invalid/photo.jpg">'
              + photo + '<p>正文</p>'.repeat(100) + photo
          }
          if (args.text.startsWith('# 清单📝')) {
            if (window.pauseRender) await new Promise((resolve) => { window.resumeRender = resolve })
            const tasks = [...args.text.matchAll(/^ *- \[([ xX])\] (.+)$/gm)]
            return '<h1>清单📝</h1>' + tasks.map((task) => {
              const [line, state, label] = task
              const offset = task.index + line.indexOf('[') + 1
              return `<li><input type="checkbox" data-task-offset="${offset}"${state === ' ' ? '' : ' checked'}> ${label}</li>`
            }).join('')
          }
          if (args.text === '第二篇正文')
            return '<h1>第二篇正文</h1>' + '<p>内容</p>'.repeat(90)
              + '<h2>目标 章节%20</h2><a data-href="#第二篇正文">返回标题</a>'
              + '<p>内容</p>'.repeat(30)
          return '<h1>' + args.text + '</h1><a data-href="../第二篇.md#目标%20章节%2520">前往第二篇</a>'
            + '<a data-href="assets/文件%20%231.txt">附件位置</a>'
        // Only plain, single-paragraph files here. The native suite exercises
        // Rust's lossless Markdown conversion with real formatting and images.
        case 'edit_markdown': {
          window.projections++
          const paragraph = document.createElement('p')
          paragraph.textContent = args.text
          return { content: paragraph.outerHTML, links: {} }
        }
        case 'merge_markdown': {
          if (!args.baseline.includes(args.text)) throw new Error('Incorrect Lake baseline')
          const fragment = document.createElement('template')
          fragment.innerHTML = args.lake
          return fragment.content.querySelector('p').textContent
        }
        case 'save_markdown':
          if (files[args.path] !== args.revision) throw 'CONFLICT: 磁盘已变化'
          window.writes.push(args.text)
          if (window.slow) await new Promise((resolve) => { window.release = resolve })
          files[args.path] = args.text
          return args.text
        case 'save_markdown_copy':
          window.copy = args.text
          return true
        case 'remove_folder':
          registered = false
          return
        case 'import_folder':
          window.importId = args.id
          return null
        default:
          window.unexpected = name
          throw new Error(name)
      }
    },
  }
}

const browser = await webkit.launch()
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
const errors = []
page.on('pageerror', (error) => errors.push(error.message))
page.setDefaultTimeout(8000)
const button = (name) => page.getByRole('button', { name, exact: true })
const row = (text) => page.locator('.folder-tree .row').getByText(text, { exact: true })
const rich = page.locator('.lake-root .ne-engine[contenteditable=true]:visible')
const source = page.locator('textarea.markdown-editor')

async function expectPreview(text) {
  await page.locator('.markdown-body').getByText(text, { exact: true }).waitFor()
  await button('编辑').waitFor()
  assert.equal(await button('源码').count(), 0)
  assert.equal(await rich.count(), 0)
  assert.equal(await source.count(), 0)
}

async function checkReaderGallery() {
  await page.evaluate(() => window.changes('图集'))
  await expectPreview('图集')
  await page.locator('.markdown-body img').nth(1).click()
  const position = page.locator('.image-navigation span')
  await page.locator('.lightbox .image-frame.loaded').waitFor()
  assert.equal(await position.textContent(), '2 / 3')
  await page.keyboard.press('ArrowRight')
  assert.equal(await position.textContent(), '3 / 3')
  await button('上一张').click()
  assert.equal(await position.textContent(), '2 / 3')
  await page.keyboard.press('Escape')
  await position.waitFor({ state: 'hidden' })
  assert.deepEqual(await page.evaluate(() => window.writes), [])
}

async function checkReaderTasks() {
  const original = '# 清单📝\n\n示例 `- [ ] 同名`  \n\n- [ ] 同名\n  - [X] 同名\n'
  const first = original.replace('\n- [ ]', '\n- [x]')
  const both = first.replace('[X]', '[ ]')
  const boxes = page.locator('.markdown-body input[type=checkbox]')
  await page.evaluate((text) => {
    window.changes(text)
    window.slow = true
    window.release = undefined
  }, original)
  await expectPreview('清单📝')
  await boxes.first().check()
  await page.waitForFunction(() => window.release)
  await boxes.last().press('Space')
  assert.ok(!(await boxes.last().isChecked()))
  await expectPreview('清单📝')
  await page.evaluate(() => { window.slow = false; window.release() })
  await row('第二篇.md').click()
  await expectPreview('第二篇正文')
  assert.deepEqual(await page.evaluate(() => window.writes.slice(-2)), [first, both])
  await row('第一篇.md').click()
  await expectPreview('清单📝')
  assert.ok(await boxes.first().isChecked())
  assert.ok(!(await boxes.last().isChecked()))

  const edited = first.replace('[X]', '[x]')
  await boxes.last().check()
  await button('编辑').click()
  await rich.waitFor()
  await button('源码').click()
  assert.equal(await source.inputValue(), edited)
  await button('完成').click()
  await expectPreview('清单📝')
  assert.ok(await boxes.last().isChecked())

  // A stale checkbox must not change a new task at the same source offset.
  const external = edited.replaceAll('同名', '异名')
  await page.evaluate((text) => { window.pauseRender = true; window.changes(text) }, external)
  await page.waitForFunction(() => window.resumeRender)
  await boxes.first().click()
  assert.ok(await boxes.first().isChecked())
  await page.evaluate(() => { window.pauseRender = false; window.resumeRender() })
  await page.locator('.markdown-body li').filter({ hasText: '异名' }).first().waitFor()

  await boxes.first().uncheck()
  await page.evaluate(() => window.changes('磁盘上的新内容'))
  await button('另存为…').click()
  await expectPreview('磁盘上的新内容')
  assert.equal(await page.evaluate(() => window.copy), external.replace('\n- [x]', '\n- [ ]'))
  assert.equal(await page.evaluate(() => window.writes.at(-1)), edited)
}

async function checkFolderHint() {
  const folder = button('打开文件夹 手记')
  const label = folder.locator('.label')
  await button('收起知识库栏').click()
  assert.ok(await label.isHidden())
  const icon = await folder.locator('svg').boundingBox()
  const group = await button('打开文件夹').locator('svg:visible').boundingBox()
  assert.ok(icon.width < group.width && icon.height < group.height)
  await folder.hover()
  assert.ok(await label.isVisible())
  assert.equal(await label.innerText(), '手记')
  const item = await folder.boundingBox()
  assert.ok((await label.boundingBox()).x >= item.x + item.width)
  if (process.env.QIMO_PREVIEWS)
    await page.screenshot({ path: process.env.QIMO_PREVIEWS + '/folder-hint.png' })
  await page.mouse.move(3, 3)
  assert.ok(await label.isHidden())
  await button('展开知识库栏').click()
  assert.ok(await label.isVisible())
}

try {
  await serveApp(page, errors)
  await page.addInitScript(install)
  await page.goto(origin)
  await button('打开文件夹').click()
  await row('子目录').waitFor()
  await checkFolderHint()
  assert.deepEqual(await page.evaluate(() => window.pages), [['', 0]])
  assert.ok(await page.locator('.folder-tree .row').count() < 50)
  const scroll = page.locator('.folder-tree .tree')
  await scroll.evaluate((el) => { el.scrollTop = el.scrollHeight })
  await row('笔记99999.md').waitFor()
  assert.deepEqual(await page.evaluate(() => window.pages), [['', 0], ['', 99500]])
  await scroll.evaluate((el) => { el.scrollTop = 0 })
  await row('子目录').click()
  await row('第一篇.md').click()
  await expectPreview('初始内容')
  await page.keyboard.press('Meta+s')
  assert.equal(await page.locator('.notice').count(), 0)
  assert.deepEqual(await page.evaluate(() => window.writes), [])
  await checkReaderGallery()
  await page.evaluate(() => window.changes('原文'))
  await expectPreview('原文')
  assert.equal(await page.evaluate(() => window.projections), 0)
  if (process.env.QIMO_PREVIEWS)
    await page.screenshot({ path: process.env.QIMO_PREVIEWS + '/folder.png' })
  await page.keyboard.press('e')
  await rich.getByText('原文', { exact: true }).click()
  assert.ok(await rich.evaluate((editor) => editor === document.activeElement))
  assert.deepEqual(await page.evaluate(() => window.writes), [])
  // Restoring the folder must not restore edit mode or ignore a remapped shortcut.
  await page.evaluate(() => localStorage.setItem('shortcuts.v1', JSON.stringify({ 'edit-document': 'KeyD' })))
  await page.reload()
  await row('子目录').click()
  await row('第一篇.md').click()
  await expectPreview('初始内容')
  await page.getByText('附件位置', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => window.revealed), {
    folderId: 'root', path: '子目录/assets/文件 #1.txt', copy: false,
  })
  assert.equal(await button('编辑').getAttribute('title'), '编辑 D')
  await page.keyboard.press('e')
  await expectPreview('初始内容')
  await page.evaluate(() => window.changes('原文'))
  await expectPreview('原文')
  await page.keyboard.press('d')
  await rich.getByText('原文', { exact: true }).waitFor()
  await button('源码').click()
  assert.equal(await source.inputValue(), '原文')
  await button('富文本').click()
  await rich.getByText('原文', { exact: true }).waitFor()
  await button('完成').click()
  await expectPreview('原文')
  await button('编辑').click()
  await rich.getByText('原文', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => window.writes), [])

  await page.keyboard.press('Meta+ArrowRight')
  await page.keyboard.insertText('修改中的草稿')
  await page.evaluate(() => window.changes('外部修改'))
  await button('另存为…').waitFor()
  await row('第二篇.md').click()
  assert.equal((await rich.innerText()).trim(), '原文修改中的草稿')
  assert.deepEqual(await page.evaluate(() => window.writes), [])
  await button('另存为…').click()
  await rich.getByText('外部修改', { exact: true }).waitFor()
  assert.equal(await page.evaluate(() => window.copy), '原文修改中的草稿')
  await button('源码').click()
  assert.equal(await source.inputValue(), '外部修改')
  await page.evaluate(() => { window.slow = true })
  await source.fill('异步写入')
  await page.waitForFunction(() => window.release)
  await source.press('End')
  await page.keyboard.insertText('后继续输入')
  await page.evaluate(() => { window.slow = false; window.release() })
  await button('富文本').click()
  await rich.getByText('异步写入后继续输入', { exact: true }).click()
  assert.deepEqual(await page.evaluate(() => window.writes), ['异步写入', '异步写入后继续输入'])
  await page.keyboard.press('Meta+ArrowRight')
  await page.keyboard.insertText('富文本修改')
  await button('源码').click()
  const revised = '异步写入后继续输入富文本修改'
  assert.equal(await source.inputValue(), revised)
  await button('完成').click()
  await expectPreview(revised)
  await page.getByText('前往第二篇').click()
  await expectPreview('第二篇正文')
  const heading = page.locator('.markdown-body h2')
  await page.waitForFunction(() => document.querySelector('.markdown-body').parentElement.scrollTop > 1000)
  assert.ok((await heading.boundingBox()).y < 200)
  await page.locator('.markdown-body a').click()
  assert.ok((await page.locator('.markdown-body h1').boundingBox()).y < 200)
  await button('编辑').click()
  await rich.getByText('第二篇正文', { exact: true }).waitFor()
  await row('第一篇.md').click()
  await expectPreview(revised)
  assert.deepEqual(await page.evaluate(() => window.writes), ['异步写入', '异步写入后继续输入', revised])
  await checkReaderTasks()
  await page.evaluate((text) => window.changes(text), revised)
  await expectPreview(revised)
  await page.keyboard.press('d')
  await rich.getByText(revised, { exact: true }).waitFor()
  await button('源码').click()
  await source.fill('尚未保存')
  await page.evaluate(() => window.changes(null))
  await button('放弃草稿').click()
  await page.getByRole('dialog').getByRole('button', { name: '放弃草稿' }).click()
  await page.locator('.local-folder').waitFor()
  await button('打开文件夹 手记').click({ button: 'right' })
  assert.equal(await button('导出').count(), 0)
  await button('转为知识库').click()
  await page.waitForFunction(() => window.importId === 'root')
  await button('添加知识库').click()
  await button('导入文件夹').click()
  await page.waitForFunction(() => window.importId === null)
  await button('打开文件夹 手记').hover()
  await button('更多操作 手记').click()
  await button('移除').click()
  await button('移除文件夹').click()
  await page.locator('.start').waitFor()
  assert.equal(await page.evaluate(() => window.unexpected), undefined)
  assert.deepEqual(errors, [])
  console.log('100k tree jump, reader tasks, E to edit, Lake/source, conflict and deletion, save races, navigation and folder menus passed')
} finally {
  await browser.close()
}

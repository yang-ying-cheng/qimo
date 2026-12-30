// Isolated WebKit, mocked Tauri. No user's folder or library is opened.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

function install() {
  localStorage.setItem('reading-preferences', JSON.stringify({ restoreTabs: false }))
  const root = { id: 'root', name: '本地', path: '/fixture' }
  const doc = (id) => ({ id, baseId: 1, parentId: null, title: '笔记' + id, hasChildren: false })
  const name = (index) => '文件' + index + '.md'
  window.isTauri = true
  window.requests = []
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' } },
    transformCallback() { return 1 },
    unregisterCallback() {},
    async invoke(command, args) {
      switch (command) {
        case 'plugin:event|listen': return 1
        case 'list_folders': return []
        case 'pick_folder': return root
        case 'take_opened_folder': return null
        case 'load_workspace': return {
          books: [{ id: 1, name: '测试库', hasDocuments: true }], baseId: 1, activeId: null,
          docs: [doc(1), doc(2), doc(3)], ancestors: [], initialChildren: [],
        }
        case 'load_document': return { content: '', tag: null }
        case 'list_folder': return {
          total: 100000,
          entries: Array.from({ length: 500 }, (_, i) => ({ name: name(i + args.offset), directory: false })),
        }
        case 'batch_targets': {
          const { range, limit, offset } = args.page
          if (range) return Array.from({ length: limit }, (_, i) => ({
            title: name(offset + i), path: name(offset + i),
          }))
          return []
        }
        case 'batch_run': {
          const { notes, all, action } = args.request
          window.requests.push([action, all, notes.length, args.token])
          return { action, changes: [], changed: all ? 100000 - notes.length : notes.length,
            token: 'fixture', examples: ['预览示例'] }
        }
        case 'search_preferences': throw Error('legacy')
        default: return
      }
    },
  }
}

const browser = await webkit.launch()
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
const errors = []
page.on('pageerror', (error) => errors.push(error.message))
page.setDefaultTimeout(6000)
const button = (name) => page.getByRole('button', { name, exact: true })
const row = (name) => page.locator('.tree-pane .row').getByText(name, { exact: true })
const dialog = page.getByRole('dialog')
const action = (name) => dialog.getByRole('button', { name, exact: true })
try {
  await serveApp(page, errors)
  await page.addInitScript(install)
  await page.goto(origin)
  await button('批量管理').click()
  await row('笔记1').click()
  await row('笔记3').click({ modifiers: ['Shift'] })
  await button('管理选中文档').click()
  await action('重命名').click()
  await dialog.getByLabel('前缀').fill('周记')
  await action('预览').click()
  await action('确认重命名').waitFor()
  assert.deepEqual(await page.evaluate(() => window.requests), [['rename', false, 3, undefined]])
  await dialog.getByLabel('前缀').fill('日志')
  assert.equal(await action('确认重命名').count(), 0)
  await action('预览').click()
  await action('确认重命名').click()
  await action('完成').click()

  await button('打开文件夹').click()
  await row('文件0.md').waitFor()
  await button('批量管理').click()
  await row('文件1.md').click()
  await page.locator('.folder-tree .tree').evaluate((el) => { el.scrollTop = 513 * 32 })
  await row('文件514.md').click({ modifiers: ['Shift'] })
  await page.getByText('管理（514）', { exact: true }).waitFor()
  await button('全选').click()
  await row('文件514.md').click()
  await button('管理选中文档').click()
  await action('删除').click()
  await action('预览').click()
  await action('确认删除').waitFor()
  assert.deepEqual(await page.evaluate(() => window.requests.at(-1)), ['delete', true, 1, undefined])
  await action('取消').click()
  await button('退出多选').click()
  await row('文件514.md').click({ button: 'right' })
  await button('重命名').click()
  assert.equal(await dialog.getByLabel('名称').inputValue(), '文件514')
  await action('取消').click()
  await button('新建文件或文件夹').click()
  await button('新建 Markdown 文件').click()
  await dialog.getByLabel('名称').fill('项目记录')
  await action('创建').click()
  await dialog.waitFor({ state: 'hidden' })
  assert.deepEqual(await page.evaluate(() => window.requests.at(-1)), ['newFile', false, 0, undefined])
  assert.deepEqual(errors, [])
  console.log('Batch preview invalidation, apply, 100k range, exclusions and file menus passed')
} catch (error) {
  console.error(errors, await page.locator('body').innerText().then((t) => t.slice(0, 500)))
  throw error
} finally {
  await browser.close()
}

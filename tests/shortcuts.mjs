// Exercise real keyboard input in the same WebKit context across a reload.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { installFixture } from './editor-fixture.mjs'
import { origin, serveApp, serveImages } from './webkit.mjs'

const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
const errors = []
page.setDefaultTimeout(6000)
page.on('pageerror', (error) => errors.push(error.message))
page.on('console', (message) => {
  if (message.type() === 'error') errors.push(message.text().slice(0, 180))
})
const button = (name) => page.getByRole('button', { name, exact: true })
const row = (id) => page.locator('[data-command="' + id + '"]')
const binding = (id) => row(id).locator('.shortcut')
const press = (key) => page.keyboard.press(key)
const saved = () => page.evaluate(() => JSON.parse(localStorage.getItem('shortcuts.v1') || '{}'))
const body = page.locator('.ne-engine[contenteditable=true]:visible')
const status = page.locator('.shortcuts [role=status]')
const title = page.getByRole('textbox', { name: '文档标题' })
const previews = process.env.QIMO_PREVIEWS

async function bind(id, key) {
  await binding(id).click()
  await press(key)
  assert.equal(await page.locator('.shortcut.active').count(), 0, await status.innerText())
}
async function open() {
  await press('Meta+Alt+/')
  await binding('search').waitFor()
}
async function close() {
  await press('Escape')
  await page.locator('.workspace:not([inert])').waitFor()
}
async function focus() {
  await title.click()
  await press('Enter')
  await page.waitForFunction(() =>
    document.activeElement?.matches('.ne-engine[contenteditable=true]'),
  )
}

async function run() {
  await serveApp(page, errors)
  const icon = await serveImages(page, /^\/(images|preview|originals)\/42$/)
  await page.addInitScript(installFixture, icon.toString('base64'))
  await page.goto(origin)
  await body.waitFor()
  await press('Meta+,')
  await button('快捷键').click()
  await binding('bold').waitFor()
  const editable = await page.locator('.shortcut:enabled').count()
  assert.ok(editable >= 60)
  console.log('Editable shortcuts:', editable)
  assert.equal(await binding('copy').isDisabled(), true)
  await bind('edit-document', 'j')
  await bind('publish', 'Meta+Alt+r')
  assert.deepEqual(await saved(), { 'edit-document': 'KeyJ', publish: 'Cmd+Alt+KeyR' })
  await bind('edit-document', 'e')
  await bind('publish', 'Meta+r')
  assert.deepEqual(await saved(), {})
  await button('格式').click()
  if (previews) await page.screenshot({ path: previews + '/shortcuts.png' })
  assert.equal(await row('save').count(), 0)
  assert.match(await row('bold').innerText(), /\*\*x\*\*/)
  const query = page.getByRole('textbox', { name: '搜索快捷键' })
  await query.fill('粗体')
  assert.equal(await page.locator('.shortcuts .row').count(), 1)
  await query.fill('')
  await button('全部').click()
  await binding('bold').click()
  await page.evaluate(() => {
    window.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'g', code: 'KeyG', metaKey: true, isComposing: true }),
    )
  })
  assert.equal(await page.locator('.shortcut.active').count(), 1)
  await press('Meta+s')
  assert.match(await status.innerText(), /保存/)
  await press('Meta+q')
  assert.match(await status.innerText(), /保留/)
  await press('b')
  assert.match(await status.innerText(), /按住/)
  await press('Escape')
  assert.deepEqual(await saved(), {})
  await bind('bold', 'Meta+Shift+b')
  await bind('search', 'Meta+p')
  await bind('italic', 'Backspace')
  await bind('link', 'Meta+k')
  await button('恢复搜索全部知识库默认快捷键').click()
  assert.match(await status.innerText(), /链接/)
  assert.equal((await saved()).search, 'Cmd+KeyP')
  await button('返回设置').click()
  await button('深色').click()
  await button('快捷键').click()
  await binding('bold').waitFor()
  if (previews) {
    await page.setViewportSize({ width: 780, height: 540 })
    await page.screenshot({ path: previews + '/shortcuts-dark.png' })
    await page.setViewportSize({ width: 1220, height: 810 })
  }
  await close()
  assert.equal(await page.locator('.tools kbd').innerText(), '⌘ P')
  await press('Meta+p')
  await page.getByRole('textbox', { name: '搜索全部知识库' }).waitFor()
  await close()
  const previous = await saved()
  await page.reload()
  await body.waitFor()
  assert.deepEqual(await saved(), previous)
  assert.equal(await page.locator('.tools kbd').innerText(), '⌘ P')
  console.log('Settings, conflicts, filters, cancellation, clearing, theme and reload passed')

  await focus()
  await press('Meta+b')
  await press('Meta+i')
  await page.keyboard.insertText('普通正文')
  await press('Meta+Shift+b')
  await page.keyboard.insertText('新的粗体')
  await press('Meta+s')
  await page.waitForFunction(() => window.notes[0].plainText?.includes('新的粗体'))
  const content = await page.evaluate(() =>
    window.notes[0].content.replace(/<\/?span\b[^>]*>/g, ''),
  )
  assert.match(content, /<strong>[^<]*新的粗体<\/strong>/)
  assert.doesNotMatch(content, /<strong>[^<]*普通正文|<em>/)
  await press('Meta+z')
  assert.doesNotMatch(await body.innerText(), /新的粗体/)
  await press('Meta+Shift+z')
  assert.match(await body.innerText(), /新的粗体/)
  await press('Meta+k')
  await page.waitForFunction(
    () => document.activeElement?.tagName === 'INPUT' && !document.querySelector('.modal'),
  )
  await press('Escape')
  await page.locator('.library .document').getByText('文档2', { exact: true }).click()
  await body.getByText('原始正文2').waitFor()
  await open()
  // Free the default reopen-tab binding before assigning it to the editor.
  await bind('restore-tab', 'Backspace')
  await bind('table', 'Meta+Shift+t')
  await bind('image', 'Control+Shift+i')
  await bind('math', 'Control+Shift+m')
  await close()
  await focus()
  await press('Meta+Shift+t')
  await body.locator('table').first().waitFor()
  console.log('Old and new editor keys, undo, redo, link and table insertion passed')

  await page.locator('.library .document').getByText('文档3', { exact: true }).click()
  await body.getByText('原始正文3').waitFor()
  await focus()
  const picker = page.waitForEvent('filechooser')
  await press('Control+Shift+i')
  await (await picker).setFiles('tests/fixtures/note-512.png')
  await body.locator('img.ne-image').first().waitFor()
  assert.equal(await page.evaluate(() => window.imageWrites), 1)
  await page.locator('.library .document').getByText('文档2', { exact: true }).click()
  await body.locator('table').first().waitFor()
  await body.getByText('原始正文2').click()
  await press('Control+Shift+m')
  await page.waitForFunction(() =>
    window.katex?.renderToString('\\ce{H2O}', { throwOnError: false }).includes('katex'),
  )
  await press('Escape')
  await open()
  await bind('openSearchPanel', 'Control+Shift+f')
  await close()
  await page.evaluate(() => {
    window.notes[3].content = '<p><span>长文档</span></p>'.repeat(200)
  })
  await page.locator('.library .document').getByText('文档4', { exact: true }).click()
  await body.getByText('长文档').first().waitFor()
  const panel = page.locator('.ne-ui-search-panel:visible')
  await focus()
  for (const key of ['Meta+f', 'Meta+Shift+f']) {
    await press(key)
    assert.equal(await panel.count(), 0)
  }
  await press('Control+Shift+f')
  await panel.waitFor()
  await panel.locator('.ne-ui-search-panel-close-btn').click()
  await panel.waitFor({ state: 'hidden' })
  await open()
  await button('恢复全部默认').click()
  await button('确认恢复').click()
  assert.deepEqual(await saved(), {})
  await close()
  for (const key of ['Meta+Shift+f', 'Meta+f']) {
    await focus()
    await press(key)
    await panel.waitFor()
    await panel.locator('.ne-ui-search-panel-close-btn').click()
    await panel.waitFor({ state: 'hidden' })
  }
  console.log('Virtual editor search rebind, old key suppression and default aliases passed')
  await press('Meta+k')
  await page.getByRole('textbox', { name: '搜索全部知识库' }).waitFor()
  await close()
  assert.deepEqual(errors, [])
  console.log('Image picker, local math loader, reset and search passed')
}

try {
  await run()
} catch (error) {
  console.error(errors, (await page.locator('body').innerText()).slice(-350))
  if (previews) await page.screenshot({ path: previews + '/error.png' })
  throw error
} finally {
  await browser.close()
}

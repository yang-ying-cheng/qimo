// WebKit with real Lake and browser-local notes. Set QIMO_BASELINE_DIST to
// check the same input events against an earlier build.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { installFixture } from './editor-fixture.mjs'
import { origin, serveApp, serveImages } from './webkit.mjs'

const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
const errors = []
page.setDefaultTimeout(8000)
page.on('pageerror', (error) => errors.push(error.message))
const body = page.locator('.ne-engine[contenteditable=true]:visible')
const insert = (text) => page.keyboard.insertText(text)
const focused = () =>
  page.waitForFunction(() => document.activeElement?.matches('.ne-engine[contenteditable=true]'))
const saved = () =>
  page.waitForFunction(() => document.querySelector('.save')?.textContent.includes('已保存'))
const firstLine = async () => (await body.innerText()).split('\n')[0]
const open = async (id) => {
  await page
    .locator('.library .document')
    .getByText('文档' + id, { exact: true })
    .click()
  await body
    .getByText('原始正文' + id, { exact: false })
    .first()
    .waitFor()
  await focused()
}

// Model the marked text that WebKit renders before Lake receives the commit.
// Set the native caret explicitly because synthetic composition events alone
// do not change the DOM or expose a selection reset.
async function compose(text) {
  return body.evaluate((el, text) => {
    const selection = getSelection()
    const node = selection.focusNode
    const offset = selection.focusOffset
    if (node.nodeType !== Node.TEXT_NODE) throw Error('Expected a text caret')
    el.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
    el.dispatchEvent(new CompositionEvent('compositionupdate', { data: text, bubbles: true }))
    const args = {
      inputType: 'insertCompositionText',
      data: text,
      isComposing: true,
      bubbles: true,
    }
    el.dispatchEvent(new InputEvent('beforeinput', args))
    node.insertData(offset, text)
    selection.collapse(node, offset + text.length)
    el.dispatchEvent(new InputEvent('input', args))
    window.commit = (value) => {
      node.deleteData(offset, text.length)
      selection.collapse(node, offset)
      el.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: value }))
    }
    return offset + text.length
  }, text)
}

async function run() {
  await serveApp(page, errors, { baseline: process.env.QIMO_BASELINE_DIST })
  const icon = await serveImages(page, /^\/(images|preview|originals)\/42$/)
  await page.addInitScript(installFixture, icon.toString('base64'))
  await page.goto(origin)
  await focused()
  await insert('开始')
  await page.waitForTimeout(150)
  const caret = await compose('qimo')
  await page.waitForTimeout(880)
  assert.equal(
    await page.evaluate(() => getSelection().focusOffset),
    caret,
    'Autosave reset the marked text caret',
  )
  assert.equal(await page.evaluate(() => window.writes.length), 0)
  await page.keyboard.press('Meta+s')
  assert.equal(await page.evaluate(() => window.writes.length), 0)
  await page.evaluate(() => window.commit('栖墨'))
  await saved()
  assert.equal(await firstLine(), '开始栖墨原始正文1')
  assert.equal(await page.evaluate(() => window.writes.length), 1)
  await insert('xyz987')
  await saved()
  const expected = '开始栖墨xyz987原始正文1'
  assert.equal(await firstLine(), expected)
  await page.reload()
  await focused()
  assert.equal(await firstLine(), expected)
  console.log('IME caret, manual save during composition, post-save typing and reload passed')

  await page.evaluate(() => {
    const api = window.__TAURI_INTERNALS__
    const invoke = api.invoke
    window.inFlight = 0
    window.maxWrites = 0
    api.invoke = async (name, args) => {
      if (name !== 'save_document') return invoke(name, args)
      window.maxWrites = Math.max(window.maxWrites, ++window.inFlight)
      try {
        if (window.slow) await new Promise((resolve) => setTimeout(resolve, 120))
        if (window.pause)
          await new Promise((resolve) => {
            window.releaseWrite = resolve
          })
        return await invoke(name, args)
      } finally {
        window.inFlight--
      }
    }
  })
  await open(2)
  await page.evaluate(() => {
    window.slow = true
  })
  let sequence = ''
  const start = Date.now()
  // Cover the 5 second deadline while input continues during the IPC round trip.
  do {
    const next = 'a' + sequence.length + 'B'
    await insert(next)
    sequence += next
    await page.waitForTimeout(35)
  } while (Date.now() - start < 6100)
  await saved()
  const writes = await page.evaluate(() => window.writes.filter((write) => write.id === 2))
  assert.equal(writes.length, 2, 'Expected one deadline write and one idle write')
  assert.equal(await firstLine(), sequence + '原始正文2')
  assert.equal(writes.at(-1).plainText.split('\n')[0], sequence + '原始正文2')
  assert.equal(await page.evaluate(() => window.maxWrites), 1)
  console.log(
    'Continuous typing across the deadline:',
    sequence.length,
    'characters,',
    writes.length,
    'writes',
  )

  await open(3)
  await page.evaluate(() => {
    window.pause = true
  })
  await insert('写入前')
  await page.waitForFunction(() => !!window.releaseWrite)
  await insert('继续输入ABC123')
  await page.evaluate(() => {
    window.pause = false
    window.releaseWrite()
  })
  await page.waitForFunction(() => window.inFlight === 0)
  assert.match(await page.locator('.save').innerText(), /保存中/)
  await open(4)
  assert.equal(await page.evaluate(() => window.maxWrites), 1)
  await page.reload()
  await focused()
  await open(3)
  assert.equal(await firstLine(), '写入前继续输入ABC123原始正文3')
  await open(2)
  assert.equal(await firstLine(), sequence + '原始正文2')
  console.log('Slow write, forced save before switching and reloaded text passed')

  // A DOM caret move can arrive a task before Lake receives selectionchange.
  // Serializing in that gap must not replace the new caret with the old one.
  await open(4)
  await insert('abcd')
  await page.waitForTimeout(120)
  await body.evaluate((el) => {
    const selection = getSelection()
    selection.collapse(selection.focusNode, 2)
    el.dispatchEvent(
      new KeyboardEvent('keydown', {
        bubbles: true,
        cancelable: true,
        code: 'KeyS',
        key: 's',
        metaKey: true,
      }),
    )
  })
  await saved()
  assert.equal(await page.evaluate(() => getSelection().focusOffset), 2)
  // A programmatic DOM selection alone doesn't update Lake's model.
  // Exercise real caret motion and insert digits across an automatic save.
  await open(5)
  await insert('abcd')
  await page.keyboard.press('ArrowLeft')
  await page.keyboard.press('ArrowLeft')
  await saved()
  assert.equal(await page.evaluate(() => getSelection().focusOffset), 2)
  await insert('123')
  await saved()
  assert.equal(await firstLine(), 'ab123cd原始正文5')
  await page.reload()
  await focused()
  await open(5)
  assert.equal(await firstLine(), 'ab123cd原始正文5')
  console.log('Caret moved immediately before snapshot and in-line edits passed')

  // The title is a controlled React input. Neither a toolbar rerender nor a
  // pending explicit save may replace the marked text or move focus into Lake.
  const title = page.getByRole('textbox', { name: '文档标题' })
  await title.focus()
  const previousWrites = await page.evaluate(() => window.writes.length)
  await title.evaluate((input) => {
    input.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
    input.value = '标题qimo'
    input.dispatchEvent(new InputEvent('input', { bubbles: true, isComposing: true }))
    input.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, isComposing: true }),
    )
  })
  await page.keyboard.press('Meta+s')
  await page.waitForTimeout(880)
  assert.equal(await title.inputValue(), '标题qimo')
  assert.ok(await title.evaluate((input) => input === document.activeElement))
  assert.equal(await page.evaluate(() => window.writes.length), previousWrites)
  await title.evaluate((input) => {
    input.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '栖墨' }))
    input.value = '标题栖墨'
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
  })
  await saved()
  assert.equal(await page.evaluate(() => window.writes.at(-1).title), '标题栖墨')
  assert.equal(await firstLine(), 'ab123cd原始正文5')
  console.log('Title IME, save barrier and focus during rerender passed')
  assert.deepEqual(errors, [])
}

try {
  await run()
} catch (error) {
  console.error(errors, (await page.locator('body').innerText()).slice(-300))
  throw error
} finally {
  await browser.close()
}

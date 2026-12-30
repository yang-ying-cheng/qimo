// Run the actual workspace and Lake in WebKit. Data stay in this browser context.
// Set QIMO_BASELINE_DIST to a previous build to run these checks against that version.
import { installFixture } from './editor-fixture.mjs'
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp, serveImages } from './webkit.mjs'

const baseline = process.env.QIMO_BASELINE_DIST
const errors = []
const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
page.setDefaultTimeout(6000)
page.on('pageerror', (error) => errors.push(error.message))
page.on('console', (message) => {
  if (message.type() === 'error') errors.push(message.text().slice(0, 200))
})

const press = (key) => page.keyboard.press(key)
const body = page.locator('.ne-engine[contenteditable=true]:visible')
const title = page.getByRole('textbox', { name: '文档标题' })
const button = (name) => page.getByRole('button', { name, exact: true })
const picture = page.locator('.lake-root img.ne-image:visible')
const note = (id) => page.evaluate((id) => window.notes[id - 1], id)
const docLink = (name) => page.locator('.library .document').getByText(name, { exact: true })

async function check(id, prefix = '原始') {
  await page.waitForFunction(
    ({ id, prefix }) => {
      const active = document.activeElement
      return (
        active?.isContentEditable &&
        active.textContent.includes(prefix + '正文' + id) &&
        !active.closest('[inert]')
      )
    },
    { id, prefix },
  )
  const text = await body.innerText()
  assert.equal(await body.count(), 1)
  assert.ok((await page.locator('.ne-engine[contenteditable=true]').count()) <= 3)
  assert.equal(await title.inputValue(), (await note(id)).title)
  assert.deepEqual(text.match(/正文\d/g), ['正文' + id])
  assert.deepEqual(await page.locator('.outline button:visible').allTextContents(), ['大纲' + id])
  assert.ok(
    await body.evaluate((el) => el.contains(getSelection().focusNode)),
    'Cursor left the active editor',
  )
}

async function open(id, prefix) {
  const { title, published } = await note(id)
  await docLink(title).click()
  if (published) await button('编辑').click()
  await check(id, prefix)
}

async function insert(marker) {
  await page.keyboard.insertText(marker)
  await body.getByText(marker, { exact: false }).first().waitFor()
}

async function run() {
  await serveApp(page, errors, { baseline })
  const icon = await serveImages(page, /^\/(images|preview|originals)\/42$/)
  if (baseline)
    await page.addInitScript(() => {
      window.baseline = true
    })
  await page.addInitScript(installFixture, icon.toString('base64'))
  await page.goto(origin)
  await body.waitFor()
  await press('Meta+Shift+o')
  await page.locator('.outline button:visible').waitFor()
  await check(1)
  await title.fill('新文档1')
  await press('Enter')
  await press('Meta+b')
  await insert('甲的加粗')
  await press('Meta+s')
  await page.waitForFunction(() => window.notes[0].plainText?.includes('甲的加粗'))
  assert.match((await note(1)).content, /<strong>.*甲的加粗.*<\/strong>/)
  await press('Shift+ArrowLeft')
  assert.equal(await page.evaluate(() => getSelection().toString()), '粗')
  await open(2)
  await press('Meta+z')
  assert.match(await body.innerText(), /原始正文2/)
  await insert('乙的修改')
  await press('Meta+z')
  assert.doesNotMatch(await body.innerText(), /乙的修改|甲的加粗/)
  await press('Meta+Shift+z')
  assert.match(await body.innerText(), /乙的修改/)
  await open(1)
  assert.match(await body.innerText(), /甲的加粗/)
  assert.equal((await note(2)).title, '文档2')
  assert.doesNotMatch((await note(2)).content, /<strong>|甲的加粗/)
  await press('Meta+z')
  const retained = !(await body.innerText()).includes('甲的加粗')
  if (!baseline) assert.ok(retained, 'Returning to the previous note lost its undo stack')
  if (retained) await press('Meta+Shift+z')
  assert.match(await body.innerText(), /甲的加粗/)
  console.log(
    'Focus, selection and document-specific formatting/undo/redo passed. Undo retained on return:',
    retained,
  )

  await open(2)
  await page.evaluate(() => window.pasteImage())
  await open(3)
  assert.equal(await picture.count(), 0)
  assert.equal(await page.evaluate(() => window.imageWrites), 1)
  assert.match(decodeURIComponent((await note(2)).content), /qimo:\/\/localhost\/images\/42/)
  await open(2)
  await picture.waitFor()
  await press(baseline ? 'Meta+Shift+e' : 'Meta+r')
  await button('编辑').waitFor()
  assert.equal(await body.count(), 0)
  await picture.click()
  await page.getByRole('dialog', { name: '图片预览' }).waitFor()
  await press('Escape')
  await button('编辑').click()
  await check(2)
  await picture.waitFor()
  await open(3)
  await insert('模式切换')
  await button(baseline ? '完成' : '发布').click()
  await page.locator('.lake-root:visible').getByText('模式切换', { exact: false }).first().waitFor()
  await button('编辑').click()
  await check(3)
  assert.match(await body.innerText(), /模式切换/)
  console.log('Pending paste, read-only, preview and editing round trip passed')

  // A failure navigating to an already loaded note must keep the draft editable.
  await open(1)
  await open(3)
  await page.evaluate(() => {
    window.rejectSave = true
  })
  await insert('未保存内容')
  await docLink('新文档1').click()
  await button('保存失败，重试').waitFor()
  assert.equal(await title.inputValue(), '文档3')
  assert.match(await body.innerText(), /未保存内容/)
  await page.evaluate(() => {
    window.rejectSave = false
  })
  for (const id of [1, 2, 3, 4, 5, 6, 3, 2, 1]) {
    await open(id)
    if (id >= 4) await insert('补充' + id)
    assert.equal(await picture.count(), id === 2 ? 1 : 0)
  }
  assert.ok((await note(3)).plainText.includes('未保存内容'))
  for (const write of await page.evaluate(() => window.writes)) {
    assert.deepEqual(
      write.plainText.match(/正文\d/g),
      ['正文' + write.id],
      'Saved content crossed documents',
    )
  }
  await page.reload()
  await check(1)
  for (const id of [2, 3, 4, 5, 6, 2, 1]) {
    await open(id)
    const marker =
      id === 1 ? '甲的加粗' : id === 2 ? '乙的修改' : id === 3 ? '模式切换' : '补充' + id
    assert.ok((await body.innerText()).includes(marker))
  }
  await open(2)
  await press('Meta+,')
  await button('从备份恢复').click()
  await page.locator('.confirm button.destructive').click()
  await check(1, '恢复')
  for (const id of [2, 3, 4, 5, 6, 1]) {
    await open(id, '恢复')
    await press('Meta+z')
    assert.match(await body.innerText(), new RegExp('恢复正文' + id))
    assert.doesNotMatch(await body.innerText(), /原始|甲的加粗|乙的修改|模式切换|补充/)
    assert.equal(await picture.count(), 0)
  }
  // Refresh a suspended document with a changed body but the exact same ID and title.
  await open(2, '恢复')
  await open(1, '恢复')
  await page.evaluate(() => {
    window.notes[1].content = window.notes[1].content.replace('恢复正文2', '最新正文2')
  })
  await open(2, '最新')
  await press('Meta+z')
  assert.match(await body.innerText(), /最新正文2/)
  await press('Meta+a')
  await press('Backspace')
  await press('Meta+s')
  await page.waitForFunction(() => window.notes[1].plainText === '')
  await open(1, '恢复')
  await page.reload()
  await check(1, '恢复')
  await docLink('文档2').click()
  await page.waitForFunction(
    () => document.activeElement?.isContentEditable && !document.activeElement.innerText.trim(),
  )
  await insert('重新开始')
  await open(1, '恢复')
  assert.equal((await note(2)).plainText, '重新开始')
  if (!baseline) {
    // A late IME notification can arrive while a recent-visit write is pending.
    await page.evaluate(() => {
      window.holdVisit = true
    })
    await open(3, '恢复')
    await button('发布').click()
    await page.waitForFunction(() => window.releaseVisit && document.querySelector('.desk[inert]'))
    await page.evaluate(() => {
      const title = document.querySelector('.doc-layer:not([inert]) input.page-title')
      title.value = '延迟提交的选词'
      title.dispatchEvent(new Event('input', { bubbles: true }))
      window.releaseVisit()
    })
    await button('编辑').waitFor()
    assert.equal((await note(3)).title, '延迟提交的选词')
  }
  assert.deepEqual(errors, [])
  console.log('Six-document navigation, page reload and same-ID database replacement passed')
}

try {
  await run()
} catch (error) {
  console.error(
    errors,
    await page.evaluate(() => ({
      active: document.activeElement?.className,
      selection: getSelection().toString(),
      visible: document.body.innerText.slice(-250),
      loads: window.loads,
      writes: window.writes.map(({ id, title, plainText }) => ({ id, title, plainText })),
    })),
  )
  throw error
} finally {
  await browser.close()
}

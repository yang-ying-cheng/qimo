import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { installFixture } from './editor-fixture.mjs'
import { origin, serveApp, serveImages } from './webkit.mjs'

const browser = await webkit.launch({ headless: true })
const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
const errors = []
const requests = new Set()
page.setDefaultTimeout(6500)
page.on('pageerror', (error) => {
  errors.push(error.message)
  console.error(error.message)
})
const click = (name) => page.getByRole('button', { name, exact: true }).click()
const press = (key) => page.keyboard.press(key)
const photo = page.locator('.lake-root .ne-image-box:visible').first()
const bar = page.getByRole('toolbar', { name: '图片工具栏' })
const focus = () => page.waitForFunction(() => document.activeElement?.isContentEditable)
const saved = () =>
  page.waitForFunction(() => document.querySelector('.save')?.textContent.includes('已保存'))
const snapshot = async () => {
  await saved()
  const html = await page.evaluate(() => window.notes[0].content)
  return [...html.matchAll(/name="image" value="data:([^"]+)"/g)].map((m) =>
    JSON.parse(decodeURIComponent(m[1])),
  )
}
const shot = async (name) => {
  if (process.env.QIMO_PREVIEWS)
    await page.screenshot({ path: process.env.QIMO_PREVIEWS + '/' + name + '.png' })
}

try {
  await serveApp(page, errors)
  const png = await serveImages(page, /^\/(images|preview|originals)\/(42|43)$/, requests)
  await page.addInitScript(installFixture, png.toString('base64'))
  await page.addInitScript(() => {
    const api = window.__TAURI_INTERNALS__
    const invoke = api.invoke
    window.visits = []
    window.pages = []
    window.recognition = []
    api.invoke = async (name, args) => {
      if (name === 'recognize_image_text') {
        window.recognition.push(args.id)
        return '海报宽度\n1200 mm'
      }
      if (name === 'open_url') return window.visits.push(args.url)
      if (name === 'open_page') return window.pages.push(args.url)
      if (name === 'close_page') return window.pages.push('closed')
      if (name === 'save_image_info' && window.replacement) {
        await new Promise((resolve) => setTimeout(resolve, 250))
        return { id: 43, width: 400, height: 300 }
      }
      return invoke(name, args)
    }
    const exec = document.execCommand.bind(document)
    document.execCommand = (command, ...args) => {
      if (command !== 'copy') return exec(command, ...args)
      if (document.activeElement.matches('textarea')) {
        window.copied = document.activeElement.value
        return true
      }
      const data = new DataTransfer()
      const event = new ClipboardEvent('copy', { bubbles: true, cancelable: true })
      Object.defineProperty(event, 'clipboardData', { value: data })
      getSelection().anchorNode.dispatchEvent(event)
      window.copied = data.getData('text/html')
      return event.defaultPrevented
    }
  })

  await page.goto(origin)
  await focus()
  await page.evaluate(() => window.pasteImage())
  await photo.waitFor()
  await saved()
  await photo.hover()
  await page.locator('.image-quick').waitFor()
  assert.equal(await bar.count(), 0)
  await photo.click()
  await bar.waitFor()
  await shot('image-tools')
  const corner = await page.locator('.ne-ui-image-resizer-handler.ne-resizer-br').boundingBox()
  await page.mouse.move(corner.x + corner.width / 2, corner.y + corner.height / 2)
  await page.mouse.down()
  await page.mouse.move(corner.x - 65, corner.y - 65, { steps: 10 })
  await page.mouse.up()
  await page.waitForFunction(() => document.querySelector('.ne-image-box').offsetWidth < 500)
  await photo.click()
  await click('宽高')
  const sizeField = page.getByLabel('宽度')
  for (const [percent, pixels] of [
    [25, 128],
    [50, 256],
    [75, 384],
    [100, 512],
  ]) {
    await click(percent + '%')
    assert.equal(await sizeField.inputValue(), String(pixels))
    assert.equal(await page.getByLabel('高度').inputValue(), String(pixels))
    assert.equal(Math.round((await photo.boundingBox()).width), pixels)
  }
  await sizeField.fill('411')
  await press('Escape')
  assert.equal(Math.round((await photo.boundingBox()).width), 512)
  await click('宽高')
  await page.getByLabel('高度').fill('320')
  assert.equal(await page.getByLabel('宽度').inputValue(), '320')
  await press('Enter')
  assert.equal(Math.round((await photo.boundingBox()).width), 320)
  await click('旋转图片')
  await click('裁剪')
  const crop = page.getByRole('dialog', { name: '裁剪图片' })
  await crop.locator('.selection').waitFor()
  const box = await crop.locator('.stage').boundingBox()
  await page.mouse.move(box.x + 64, box.y + 128)
  await page.mouse.down()
  await page.mouse.move(box.x + 448, box.y + 384, { steps: 8 })
  await page.mouse.up()
  await shot('image-crop')
  await crop.getByRole('button', { name: '完成' }).click()
  const checkBox = async (width, height) => {
    const bounds = await photo.boundingBox()
    assert.deepEqual([Math.round(bounds.width), Math.round(bounds.height)], [width, height])
  }
  await checkBox(240, 160)
  await click('裁剪')
  await press('Escape')
  await crop.waitFor({ state: 'hidden' })
  await checkBox(240, 160)
  await click('宽高')
  await click('50%')
  await checkBox(192, 128)
  await page.getByLabel('高度').fill('160')
  await press('Enter')
  await checkBox(240, 160)
  await click('样式')
  await click('图片阴影')
  await page.locator('.ne-image-style-shadow').waitFor()
  await click('样式')
  await click('图片描边')
  await click('图片对齐方式')
  await click('居中对齐')
  await page.locator('[ne-alignment="center"] .ne-image-style-stroke').waitFor()
  await click('图片链接')
  const address = page.getByLabel('链接地址')
  await address.fill('javascript:alert(1)')
  await press('Enter')
  await page.locator('.image-popup [role=alert]').waitFor()
  await address.fill('https://example.org/hello')
  await press('Enter')
  assert.deepEqual(await page.evaluate(() => window.visits), [])
  await click('更多图片操作')
  await click('打开链接')
  assert.deepEqual(await page.evaluate(() => window.visits), ['https://example.org/hello'])
  await click('图片链接')
  await page.getByLabel('在当前页面打开').check()
  await press('Enter')
  await click('更多图片操作')
  await click('打开链接')
  await page.getByRole('dialog', { name: '网页' }).waitFor()
  await click('返回笔记')
  assert.deepEqual(await page.evaluate(() => window.pages), ['https://example.org/hello', 'closed'])
  await photo.click()
  await click('描述')
  await page.waitForFunction(() =>
    document.activeElement.classList.contains('ne-image-title-content'),
  )
  await page.keyboard.insertText('附图说明')
  await press('Meta+s')
  await page.waitForFunction(() => decodeURIComponent(window.notes[0].content).includes('附图说明'))
  const [image] = await snapshot()
  assert.equal(image.rotation, 90)
  assert.equal(image.title, '附图说明')
  assert.equal(image.width, 240)
  assert.equal(image.style, 'stroke')
  assert.equal(image.link, 'https://example.org/hello')
  assert.equal(image.linkTarget, '')
  assert.deepEqual(image.crop, [0.25, 0.125, 0.75, 0.875])
  assert.equal(image.src, 'qimo://localhost/images/42')
  assert.equal(await page.evaluate(() => window.imageWrites), 1)
  assert.deepEqual([...requests].sort(), ['/images/42', '/preview/42'])
  console.log(
    'Non-destructive crop, rotation, size, style, alignment, link and active caption save passed',
  )

  await page.reload()
  await photo.waitFor()
  await page.locator('[ne-alignment="center"] .ne-image-style-stroke').waitFor()
  await page.locator('.ne-image-title-content', { hasText: '附图说明' }).waitFor()
  await checkBox(240, 160)
  await page.locator('.toggle').click()
  await page.locator('h1.page-title').waitFor()
  await photo.hover()
  await page.locator('.ne-ui-image-inner-button').first().click()
  await click('返回笔记')
  assert.deepEqual(await page.evaluate(() => window.pages), ['https://example.org/hello', 'closed'])
  assert.deepEqual(await page.evaluate(() => window.visits), [])
  await photo.click()
  const frame = page.locator('.image-frame.loaded')
  await frame.waitFor()
  assert.equal(Math.round((await frame.boundingBox()).width), 384)
  assert.equal(await bar.count(), 0)
  await press('Escape')
  await page.locator('.toggle').click()
  await page.locator('input.page-title').waitFor()
  await photo.click()
  await click('预览图片')
  await frame.waitFor()
  assert.equal(Math.round((await frame.boundingBox()).width), 384)
  assert.equal(Math.round((await frame.boundingBox()).height), 256)
  await click('查看原图')
  await frame.waitFor()
  assert.equal(Math.round((await frame.boundingBox()).width), 512)
  await press('Escape')
  await photo.click()
  await click('还原图片')
  await checkBox(512, 512)
  await press('Meta+z')
  await checkBox(240, 160)
  await photo.click()
  await click('提取图片文字')
  assert.equal(await page.getByLabel('识别结果').inputValue(), '海报宽度\n1200 mm')
  await click('复制全部')
  assert.equal(await page.evaluate(() => window.copied), '海报宽度\n1200 mm')
  await press('Escape')
  await click('识别原图文字')
  await click('关闭文字识别')
  assert.deepEqual(await page.evaluate(() => window.recognition), [42, 42])
  await click('更多图片操作')
  await click('复制图片')
  assert.match(await page.evaluate(() => window.copied), /images(?:%2F|\/)42/i)
  await click('更多图片操作')
  await click('删除图片')
  await photo.waitFor({ state: 'hidden' })
  await press('Meta+z')
  await photo.waitFor()
  await checkBox(240, 160)
  console.log('Reload, preview, original, restore, OCR actions, copy, delete and undo passed')

  await page.getByText('末尾1', { exact: false }).first().click()
  await page.waitForFunction(() => getSelection().anchorNode.textContent.includes('末尾1'))
  await press('End')
  await press('Enter')
  await page.evaluate(() => window.pasteImage())
  await page.locator('.ne-image-loaded').nth(1).waitFor()
  await saved()
  await photo.click()
  await click('批量应用')
  await click('同步图片宽度到全文')
  assert.deepEqual(
    (await snapshot()).map((v) => v.width),
    [240, 240],
  )
  await press('Meta+z')
  assert.deepEqual(
    (await snapshot()).map((v) => v.width),
    [240, 512],
  )
  await photo.click()
  await click('批量应用')
  await click('同步图片样式到全文')
  assert.deepEqual(
    (await snapshot()).map((v) => v.style),
    ['stroke', 'stroke'],
  )
  await page.evaluate(() => (window.replacement = true))
  await click('更多图片操作')
  const chooser = page.waitForEvent('filechooser')
  await click('替换图片')
  await (await chooser).setFiles({ name: 'replacement.png', mimeType: 'image/png', buffer: png })
  await page.locator('.library .document').getByText('文档2', { exact: true }).click()
  await page.getByText('原始正文2', { exact: false }).first().waitFor()
  assert.equal(await bar.count(), 0)
  const [changed, untouched] = await snapshot()
  assert.equal(changed.src, 'qimo://localhost/images/43')
  assert.equal(changed.title, '附图说明')
  assert.equal(changed.rotation, 0)
  assert.equal(untouched.src, 'qimo://localhost/images/42')
  assert.deepEqual(errors, [])
  console.log('Batch format/undo, replacement and immediate document switch passed')
} catch (error) {
  await shot('image-failure')
  throw error
} finally {
  await browser.close()
}

// Direct Lake/WebKit integration. Build in memory so this test never overwrites an app bundle.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp, serveImages } from './webkit.mjs'

const entry = `
  import React, {createElement as h, createRef} from 'react'
  import {createDocumentSession} from './documentSession'
  import LakePage from './components/LakePage'
  import ImagePreview from './components/ImagePreview'
  import './workspace.css'
  if (React !== window.React || h !== window.React.createElement)
    throw new Error('React runtime is not shared with Lake')
  const root = window.ReactDOM.createRoot(document.getElementById('app'))
  const component = createRef()
  let preview
  let documentState
  // Inspect the same task and event record that are reachable from a live card.
  const lake = window.Doc
  window.Doc = Object.create(lake, {
    createOpenEditor: { value(root, options) {
      const createTask = options.image.createUploadTask
      options.image.createUploadTask = (input) => {
        const task = createTask(input)
        window.uploadReleased = () => {
          const record = editor.getService(lake.Plugins.Image.IImageEditorService.ID)
            .getImageUploadData(task)
          return task.data === undefined && !!record && !record.file && !record.content && !record.url
        }
        return task
      }
      const editor = lake.createOpenEditor(root, options)
      return editor
    } },
  })
  window.changes = 0
  window.messages = []
  window.openPage = (content = '', reading = false) => {
    documentState = { content, reading, key: (documentState?.key ?? 0) + 1 }
    render()
  }
  window.snapshot = () => component.current.snapshot()
  window.closePage = () => { documentState = undefined; render() }
  window.focusBody = () => component.current.focusBody()
  let session
  window.saveImmediately = async (type, html, count) => {
    session = createDocumentSession(message => window.messages.push(message), () => {})
    session.editor.current = component.current
    session.doc.active = { id: 7, title: '关闭前写入' }
    window.saved = []
    try {
      window.send(type, html, count)
      const dirty = session.doc.state
      document.querySelector('main').inert = true
      await session.flush()
      return { dirty, state: session.doc.state, saved: window.saved }
    } finally {
      session.dispose()
      session = undefined
      document.querySelector('main').inert = false
    }
  }
  function render() {
    window.ReactDOM.flushSync(() => root.render(h('main', {className:'desk',style:{height:'100%'}},
      documentState && h(LakePage, {
        ...documentState, pageId:documentState.key, front:true, ref:component, title:'图片验证', outline:true,
        onPreview: view => { preview = view; render() },
        onChanged: () => { window.changes++; session?.changed() },
        onFail: message => window.messages.push(message),
      }),
      preview && h(ImagePreview, { ...preview, onClose: () => { preview = undefined; render() } }),
    )))
  }
  window.openPage()
`
const images = new Set()
const errors = []
const browser = await webkit.launch({ headless: true })

async function run() {
  const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
  page.setDefaultTimeout(6000)
  page.on('pageerror', (error) => {
    errors.push(error.message)
    console.error(error.message)
  })
  page.on('console', (msg) => {
    if (msg.type() === 'error') {
      errors.push(msg.text().slice(0, 180))
      console.log('WebKit', msg.text().slice(0, 180))
    }
  })
  await serveApp(page, errors, { entry })
  const icon = await serveImages(page, /^\/(images|preview|originals|tiles)\//, images)
  await page.addInitScript((base64) => {
    window.png = 'data:image/png;base64,' + base64
    const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0))
    window.writes = 0
    window.links = []
    window.__TAURI_INTERNALS__ = {
      async invoke(name, data, options) {
        if (name === 'cancel_attachment_upload') {
          window.cancelledFile = true
          return
        }
        if (name === 'upload_attachment') {
          if (window.failFile) throw new Error('磁盘已满')
          const headers = options.headers
          if (!(data instanceof Uint8Array)) throw new Error('附件应当分块传输')
          const position = Number(headers['x-qimo-offset'])
          ;(window.chunks ??= []).push([position, data.length])
          await new Promise((resolve) => setTimeout(resolve, 100))
          return position + data.length === Number(headers['x-qimo-size'])
            ? 'https://qimo.invalid/attachments/' + 'a'.repeat(64) + '?name=' + headers['x-qimo-name']
            : null
        }
        if (name === 'export_attachment') {
          window.downloaded = data
          return true
        }
        if (name === 'save_document') {
          window.saved.push(data)
          return
        }
        if (name === 'open_url') {
          window.links.push(data.url)
          return
        }
        if (name === 'get_image_info') {
          return window.tall
            ? { id: data.id, width: 512, height: 65536, tileHeight: 2048 }
            : { id: data.id, width: 512, height: 512, tileHeight: null }
        }
        if (name !== 'save_image_info') throw new Error(name)
        if (!(data instanceof Uint8Array) || data.length !== bytes.length)
          throw new Error('binary IPC required')
        window.writes++
        await new Promise((resolve) => setTimeout(resolve, 50))
        if (window.fail) throw new Error('测试写入失败')
        return { id: 42, width: 512, height: 512 }
      },
    }

    window.send = (type, html, file = true) => {
      const data = new DataTransfer()
      if (html) data.setData('text/html', html)
      for (let i = 0; i < Number(file); i++) {
        data.items.add(new File([bytes], 'shot-' + i + '.png', { type: 'image/png' }))
      }
      const editor = document.querySelector('.ne-engine[contenteditable=true]')
      const { left, top } = editor.getBoundingClientRect()
      const common = { bubbles: true, cancelable: true }
      const event =
        type === 'paste'
          ? new ClipboardEvent(type, common)
          : new DragEvent(type, { ...common, clientX: left + 40, clientY: top + 20 })
      Object.defineProperty(event, type === 'paste' ? 'clipboardData' : 'dataTransfer', {
        value: data,
      })
      editor.dispatchEvent(event)
    }
  }, icon.toString('base64'))

  await page.goto(origin)
  const body = page.locator('.ne-engine[contenteditable=true]').first()
  await body.waitFor()
  if (process.argv.includes('--long')) {
    await longNotes(page)
    assert.deepEqual(errors, [])
    return
  }
  await body.click()
  await page.keyboard.press('Meta+b')
  await page.keyboard.insertText('富文本')
  const formatted = await page.evaluate(() => snapshot())
  assert.match(formatted.content, /<strong>.*富文本.*<\/strong>/)
  await page.keyboard.press('Meta+z')
  assert.equal(await page.evaluate(async () => (await snapshot()).plainText), '')
  await page.keyboard.press('Meta+Shift+z')
  assert.equal(await page.evaluate(async () => (await snapshot()).plainText), '富文本')
  // Saving must end Lake's silent serialization before the next edit.
  await page.keyboard.insertText('新')
  await page.keyboard.press('Meta+z')
  assert.equal(await page.evaluate(async () => (await snapshot()).plainText), '富文本')
  await page.evaluate(() => openPage())
  await body.waitFor()
  await page.keyboard.press('/')
  await page.waitForFunction(() => document.body.innerText.includes('代码块'))
  console.log('Bold shortcut, undo, redo and slash menu passed')
  await page.keyboard.press('Escape')
  await page.evaluate(() => openPage())
  await body.waitFor()
  await page.keyboard.press('Meta+z')
  await page.keyboard.insertText('离线图片')
  await page.evaluate(() => window.send('paste'))
  const pasted = await page.evaluate(() => window.snapshot())
  function countImages(content) {
    return (content.match(/name="image"/g) || []).length
  }
  assert.equal(countImages(pasted.content), 1)
  assert.match(decodeURIComponent(pasted.content), /"src":"qimo:\/\/localhost\/images\/42"/)
  assert.match(decodeURIComponent(pasted.content), /"originWidth":512/)
  assert.equal(pasted.plainText, '离线图片')
  assert.equal(await page.evaluate(() => uploadReleased()), true)
  await page.keyboard.press('Meta+z')
  assert.equal(countImages((await page.evaluate(() => snapshot())).content), 0)
  await page.keyboard.press('Meta+Shift+z')
  assert.equal(countImages((await page.evaluate(() => snapshot())).content), 1)

  const picture = page.locator('.lake-root img.ne-image').first()
  await picture.waitFor()
  await picture.click()
  await page.getByRole('button', { name: '预览图片' }).click()
  const preview = page.locator('.lightbox img').first()
  await preview.waitFor()
  await page.getByRole('button', { name: '放大' }).click()
  await page.getByRole('button', { name: '查看原图' }).click()
  await preview.waitFor()
  assert.ok(images.has('/originals/42') && images.has('/preview/42'))
  await page.keyboard.press('Escape')
  await preview.waitFor({ state: 'hidden' })
  await picture.dblclick()
  await preview.waitFor()
  await page.keyboard.press('Escape')
  await preview.waitFor({ state: 'hidden' })
  await page.evaluate((content) => openPage(content, true), pasted.content)
  await body.waitFor({ state: 'hidden' })
  await picture.click()
  await preview.waitFor()
  assert.equal(await page.locator('.image-navigation').count(), 0)
  await page.keyboard.press('Escape')
  await page.evaluate(() => {
    window.tall = true
  })
  await picture.click()
  await preview.waitFor()
  assert.equal(await page.locator('.lightbox .tile').count(), 0)
  await page.getByRole('button', { name: '原始尺寸' }).click()
  await page.locator('.lightbox .tile.loaded').first().waitFor({ state: 'attached' })
  const tileCount = await page.locator('.lightbox .tile').count()
  assert.ok(tileCount > 0 && tileCount <= 4)
  const hit = await preview.boundingBox()
  const x = hit.x + hit.width / 2
  await page.mouse.move(x, 410)
  await page.mouse.down()
  await page.mouse.move(x + 90, 540)
  await page.mouse.up()
  assert.ok((await preview.boundingBox()).x > hit.x)
  await page.keyboard.press('Escape')
  await page.evaluate(() => {
    window.tall = false
  })
  console.log('Long PNG preview, limited tile count and drag passed', { tileCount })
  await checkGallery(page, pasted.content)
  console.log(
    'Native paste, stable URL, double click, edit/view preview, zoom, original, Escape passed',
  )

  await page.evaluate(() => openPage())
  await body.waitFor()
  await page.evaluate(() => send('drop'))
  const dropped = await page.evaluate(() => snapshot())
  assert.equal(countImages(dropped.content), 1)
  await page.locator('[data-name="t-insert-card"]').first().click()
  const [picker] = await Promise.all([
    page.waitForEvent('filechooser'),
    page.getByTestId('card-menu-item-image').click(),
  ])
  await picker.setFiles({ name: 'chooser.png', mimeType: 'image/png', buffer: icon })
  await page.waitForFunction(() => window.writes === 3)
  const chosen = await page.evaluate(() => snapshot())
  assert.equal(countImages(chosen.content), 2)
  assert.equal(await page.evaluate(() => writes), 3)
  console.log('Finder-style drop and native Lake file chooser inserted once each')

  await page.evaluate(() => openPage())
  await body.waitFor()
  await page.locator('[data-name="t-insert-card"]').first().click()
  const [attachment] = await Promise.all([
    page.waitForEvent('filechooser'),
    page.locator('[data-testid="card-menu-item-file"]:visible').last().click(),
  ])
  const file = '原文 #1.txt'
  await attachment.setFiles({ name: file, mimeType: 'text/plain', buffer: Buffer.alloc(1048587, 97) })
  await page.waitForFunction(() => window.chunks?.length)
  const withFile = await page.evaluate(() => snapshot())
  assert.deepEqual(await page.evaluate(() => chunks), [[0, 1048576], [1048576, 11]])
  assert.ok(decodeURIComponent(withFile.content).includes('qimo.invalid/attachments/'), withFile.content)
  await page.evaluate((content) => openPage(content, true), withFile.content)
  await page.getByText(file, { exact: false }).first().click()
  await page.waitForFunction(() => window.downloaded)
  assert.equal(await page.evaluate(() => downloaded.name), file)
  await page.evaluate(() => {
    window.failFile = true
    openPage()
  })
  await body.waitFor()
  await page.locator('[data-name="t-insert-card"]').first().click()
  const [failedFile] = await Promise.all([
    page.waitForEvent('filechooser'),
    page.locator('[data-testid="card-menu-item-file"]:visible').last().click(),
  ])
  await failedFile.setFiles({ name: 'failed.txt', mimeType: 'text/plain', buffer: Buffer.from('x') })
  await page.waitForFunction(() => window.cancelledFile)
  await assert.rejects(page.evaluate(() => snapshot()), /附件未保存/)
  await page.evaluate(() => { window.failFile = false })
  console.log('Local attachment upload, save barrier, failure, viewer and filename passed')

  await page.evaluate(() => openPage())
  await body.waitFor()
  await page.evaluate(() =>
    send('paste', '<p>网页文字<img src="https://example.invalid/img.png"></p>', false),
  )
  const web = await page.evaluate(() => snapshot())
  assert.match(web.plainText, /网页文字/)
  assert.equal(countImages(web.content), 0)
  assert.match(await page.evaluate(() => messages.join('')), /外部图片/)
  await page.evaluate(() =>
    send('paste', '<p>含图网页<img src="https://example.invalid/img.png"></p>'),
  )
  await page.evaluate(() => send('paste', '<p><img src="' + png + '"></p>', false))
  const data = await page.evaluate(() => snapshot())
  assert.equal(countImages(data.content), 2)
  assert.match(data.plainText, /含图网页/)
  assert.doesNotMatch(decodeURIComponent(data.content), /data:image|blob:|example.invalid/)
  assert.equal(await page.evaluate(() => uploadReleased()), true)
  console.log('Web clipboard text, file bytes and base64 passed without remote requests')

  await page.evaluate(() => openPage())
  await body.waitFor()
  await page.keyboard.insertText('失败也要保留文字')
  await page.evaluate(() => {
    window.fail = true
    send('paste')
  })
  await assert.rejects(
    page.evaluate(() => snapshot()),
    /图片写入失败/,
  )
  const warning = page.locator('.image-failure')
  await warning.waitFor()
  await page.evaluate(() => {
    window.fail = false
  })
  await warning.getByText('重试').click()
  await warning.waitFor({ state: 'hidden' })
  await page.evaluate(() => {
    window.fail = true
    send('paste')
  })
  await warning.waitFor()
  await warning.getByText('移除图片').click()
  await warning.waitFor({ state: 'hidden' })
  const recovered = await page.evaluate(() => snapshot())
  assert.equal(countImages(recovered.content), 1)
  assert.match(recovered.plainText, /失败也要保留文字/)
  console.log('Failed cards stop saving, retry/remove keep text')

  await page.evaluate(() => {
    window.fail = false
    document.documentElement.dataset.theme = 'dark'
    send(
      'paste',
      '<p>复用图片<img src="qimo://localhost/images/42" srcset="https://example.invalid/2x.png 2x"></p>',
      false,
    )
  })
  await page.locator('.lakex-dark-theme-dark').first().waitFor({ state: 'attached' })
  const reused = await page.evaluate(() => snapshot())
  assert.equal(countImages(reused.content), 2)
  assert.doesNotMatch(decodeURIComponent(reused.content), /srcset|example.invalid/)
  assert.equal(await page.evaluate(() => writes), 8)
  console.log('Local cross-document reference and native dark mode passed')
  await page.evaluate(() => {
    send('paste', '<p><a href="https://example.invalid/page">测试链接</a></p>', false)
  })
  const linkContent = await page.evaluate(() => snapshot())
  await page.evaluate((content) => openPage(content, true), linkContent.content)
  const link = page.locator('.lake-root a').first()
  await link.waitFor()
  await link.evaluate((el) => el.click())
  assert.deepEqual(await page.evaluate(() => links), [])
  await link.click()
  assert.deepEqual(await page.evaluate(() => links), ['https://example.invalid/page'])
  console.log('Local link mock invoked only for a user click')
  images.clear()
  const large = await page.evaluate((seed) => {
    const card = seed.match(/<card .*?<\/card>/)[0]
    const content = Array.from({ length: 200 }, (_, index) => {
      const image = card
        .replace('images%2F42', 'images%2F' + (1000 + index))
        .replace(/%22id%22%3A%22[^%]+%22/, '%22id%22%3A%22img' + index + '%22')
      return (
        '<h2 id="head' + index + '"><span>文档章节' + index + '</span></h2><p>' + image + '</p>'
      )
    }).join('')
    return (
      content + '<table><tbody><tr><td><p><span>屏外表格内容</span></p></td></tr></tbody></table>'
    )
  }, pasted.content)
  for (const reading of [false, true]) {
    images.clear()
    const start = Date.now()
    await page.evaluate(
      ([content, reading]) => openPage(content, reading),
      [reading ? large.replaceAll('images%2F1', 'images%2F2') : large, reading],
    )
    await page.locator('.outline button').last().waitFor({ state: 'attached' })
    assert.equal(await page.locator('.outline button').count(), 200)
    await picture.waitFor()
    const first = Date.now() - start
    await page.waitForTimeout(1500)
    const visible = await page.locator('.lake-root ne-h2').count()
    console.log(reading ? 'Reading' : 'Editing', {
      first,
      requested: images.size,
      mounted: visible,
    })
    assert.ok(images.size < 40)
    assert.ok((await page.locator('.lake-root img[src*="/images/"]').count()) > 0)
    if (!reading) {
      assert.ok(visible < 50)
      const all = await page.evaluate(() => snapshot())
      assert.equal(countImages(all.content), 200)
      assert.match(all.plainText, /文档章节199/)
      assert.match(all.plainText, /屏外表格内容/)
      await body.click({ position: { x: 10, y: 15 } })
      await page.evaluate(() => send('paste'))
      const edited = await page.evaluate(() => snapshot())
      assert.equal(countImages(edited.content), 201)
    } else {
      await checkReadingScroll(page)
    }
    await page.locator('.outline button').nth(198).click()
    await page.waitForFunction(() => {
      const title = Array.from(document.querySelectorAll('.lake-root ne-h2')).find(
        (el) => el.textContent === '文档章节198',
      )
      return (
        title &&
        title.getBoundingClientRect().top >= 0 &&
        title.getBoundingClientRect().top < innerHeight
      )
    })
  }
  console.log('200-image document, complete outline, offscreen text and jumps passed')
  for (const [type, html, count] of [
    ['paste', '', 1],
    ['drop', '', 5],
    ['paste', '<p>图文<img src="https://example.invalid/shot.png"></p>', 1],
  ]) {
    await page.evaluate(() => openPage())
    await body.waitFor()
    const immediate = await page.evaluate((args) => saveImmediately(...args), [type, html, count])
    assert.equal(immediate.dirty, 'dirty')
    assert.equal(immediate.state, 'clean')
    assert.ok(immediate.saved.length > 0)
    for (const record of immediate.saved) {
      assert.equal(record.id, 7)
      assert.equal(countImages(record.content), count)
      assert.doesNotMatch(record.content, /blob:|data:image/)
    }
  }
  console.log('Same-turn paste or drop, immediately inert and flush via document session passed')
  assert.deepEqual(errors, [])
}

async function checkGallery(page, seed) {
  await page.evaluate((seed) => {
    const card = seed.match(/<card .*?<\/card>/)[0]
    const content = [42, 42, 43].map((id, i) => {
      const image = card.replace(/value="data:([^"]+)"/, (_, data) => {
        const value = JSON.parse(decodeURIComponent(data))
        value.id = 'pic' + i
        value.src = 'qimo://localhost/images/' + id
        value.rotation = i === 1 ? 90 : 0
        value.crop = i === 1 ? [0, 0, 0.5, 1] : [0, 0, 1, 1]
        return 'value="data:' + encodeURIComponent(JSON.stringify(value)) + '"'
      })
      return '<p>' + image + '</p>'
    }).join('')
    openPage(content, true)
  }, seed)
  const button = (name) => page.getByRole('button', { name, exact: true })
  const counter = page.locator('.image-navigation span')
  const frame = page.locator('.lightbox .image-frame.loaded')
  await page.locator('.lake-root img.ne-image').nth(1).click()
  await frame.waitFor()
  assert.equal(await counter.textContent(), '2 / 3')
  assert.match(await frame.getAttribute('style'), /rotate\(-90deg\)/)
  assert.equal(await frame.evaluate((el) => el.offsetWidth * 2), await frame.evaluate((el) => el.offsetHeight))
  await button('放大').click()
  await button('查看原图').click()
  await button('下一张').click()
  await frame.locator('img[src$="/preview/43"]').waitFor()
  assert.equal(await counter.textContent(), '3 / 3')
  assert.ok(await button('下一张').isDisabled())
  await page.keyboard.press('ArrowRight')
  assert.equal(await counter.textContent(), '3 / 3')
  await button('上一张').click()
  await frame.waitFor()
  assert.match(await frame.getAttribute('style'), /rotate\(-90deg\)/)
  await page.keyboard.press('ArrowLeft')
  await frame.waitFor()
  assert.equal(await counter.textContent(), '1 / 3')
  assert.ok(await button('上一张').isDisabled())
  assert.equal(await frame.evaluate((el) => el.offsetWidth === el.offsetHeight), true)
  await page.keyboard.press('ArrowRight')
  assert.equal(await counter.textContent(), '2 / 3')
  await page.keyboard.press('Escape')
  await counter.waitFor({ state: 'hidden' })
  console.log('Reading gallery, repeated sources, crop, rotation, original and navigation passed')
}

async function checkReadingScroll(page) {
  const height = await page.evaluate(async () => {
    const scroller = document.querySelector('.page-scroll')
    const before = scroller.scrollHeight
    const heading = document.querySelectorAll('.lake-root ne-h2')[60]
    const distance = heading.getBoundingClientRect().top - scroller.getBoundingClientRect().top - 16
    for (let i = 1; i <= 48; i++) {
      scroller.scrollTop = (distance * i) / 48
      await new Promise(requestAnimationFrame)
    }
    return before
  })
  const photos = page.locator('.lake-root ne-card[data-card-name="image"]')
  await photos.nth(60).locator('.ne-image-loaded img').waitFor()
  assert.deepEqual(await page.locator('.outline .here').allTextContents(), ['文档章节60'])
  assert.ok(images.size < 30, '阅读快滚仍在请求绝大多数途经图片')
  assert.equal(await page.locator('.page-scroll').evaluate((node) => node.scrollHeight), height)

  // Reverse with wheel input. An image skipped on the way down must still
  // load when revisited, and the single active outline marker must follow.
  const headings = page.locator('.lake-root ne-h2')
  const here = await headings.nth(60).boundingBox()
  const earlier = await headings.nth(57).boundingBox()
  await page.mouse.move(here.x + 50, here.y + 100)
  await page.mouse.wheel(0, Math.round(earlier.y - here.y))
  await photos.nth(57).locator('.ne-image-loaded img').waitFor()
  await page.waitForFunction(
    () => document.querySelector('.outline .here')?.textContent === '文档章节57',
  )
  assert.equal(await page.locator('.outline .here').count(), 1)
  const before = await page.locator('.page-scroll').evaluate((el) => el.scrollTop)
  await photos.nth(57).locator('.ne-image-loaded img').click()
  await page.locator('.lightbox img[src$="/preview/2057"]').waitFor()
  assert.equal(await page.locator('.image-navigation span').textContent(), '58 / 200')
  await page.keyboard.press('ArrowRight')
  await page.locator('.lightbox img[src$="/preview/2058"]').waitFor()
  assert.deepEqual([...images].filter((src) => src.startsWith('/preview/')), ['/preview/2057', '/preview/2058'])
  await page.keyboard.press('Escape')
  assert.equal(await page.locator('.page-scroll').evaluate((el) => el.scrollTop), before)
  console.log('Reading scroll, stable image layout, reverse wheel and outline passed')
}

try {
  await run()
} finally {
  await browser.close()
}

// Optional stress run. Construct fixtures inside WebKit, never send multi-MiB strings
// across Playwright, and only ever keep the current note and its saved version.
async function longNotes(page) {
  const sizes = { text: [1, 10], code: [500, 10000], table: [100, 1000, 3000, 10000] }
  const selected = process.argv.find((arg) => arg.startsWith('--case='))?.slice(7)
  await page.evaluate(() => {
    const marker = 'NOTE_LAST_6281'
    const utf8 = new TextEncoder()
    const first = '<p><span>首段可编辑</span></p>'

    function generate(kind, count) {
      if (kind === 'text') {
        const block = '<p><span>' + '本地知识库正文样本。'.repeat(65) + '</span></p>'
        const blocks = Math.ceil((count * 1024 * 1024) / utf8.encode(block).length)
        return first + block.repeat(blocks) + '<p><span>' + marker + '</span></p>'
      }
      if (kind === 'code') {
        const code = Array.from(
          { length: count - 1 },
          (_, i) => 'const index' + i + ' = ' + i + ';',
        )
        code.push('// ' + marker)
        const card = encodeURIComponent(
          JSON.stringify({ mode: 'javascript', code: code.join('\n') }),
        )
        return first + '<card type="block" name="codeblock" value="data:' + card + '"></card>'
      }
      const rows = Array.from({ length: count }, (_, index) => {
        const value = index + 1 === count ? marker : '内容' + index
        return (
          '<tr><td><p><span>第' +
          index +
          '行</span></p></td><td><p><span>' +
          value +
          '</span></p></td></tr>'
        )
      })
      return first + '<table><tbody>' + rows.join('') + '</tbody></table>'
    }

    const frame = () => new Promise((resolve) => requestAnimationFrame(resolve))
    window.generateLarge = () => generate('text', 10)
    window.measureOpen = async (kind, count, reading) => {
      const content = reading ? window.savedLong : generate(kind, count)
      window.savedLong = undefined
      const bytes = utf8.encode(content).length
      const started = performance.now()
      window.openStarted = started
      window.openPage(content, reading)
      await frame()
      await frame()
      const selectors = {
        text: 'ne-p',
        table: ':is(ne-table,table)',
        code: 'ne-card[data-card-name="codeblock"]',
      }
      const node = document.querySelector('.lake-root ' + selectors[kind])
      if (kind === 'code') {
        for (let i = 0; i < 120 && !node?.textContent.includes('index0'); i++) await frame()
      }
      const bounds = node?.getBoundingClientRect()
      const visible = bounds && bounds.top < innerHeight && bounds.height > 0
      const ms = Math.round(performance.now() - started)
      return {
        bytes,
        ms,
        visible: Boolean(visible),
        dom: document.querySelectorAll('.lake-root *').length,
        readyText: kind !== 'code' || node?.textContent.includes('index0'),
        hint: visible
          ? ''
          : document.querySelector('.lake-root .ne-engine')?.innerHTML.slice(0, 500),
      }
    }
    window.measureSave = async (reading) => {
      const started = performance.now()
      const firstEditMs = reading ? undefined : Math.round(started - window.openStarted)
      const { content, plainText } = await window.snapshot()
      const ms = Math.round(performance.now() - started)
      if (!reading) window.savedLong = content
      return {
        ms,
        firstEditMs,
        textChars: plainText.length,
        tail: plainText.includes(marker) && content.includes(marker),
        edited: plainText.includes('已编辑') && content.includes('已编辑'),
        end: plainText.slice(-28),
      }
    }
  })

  if (selected === 'viewer') return compareViewers(page)
  if (!selected || selected === 'jump') {
    await page.evaluate(() => {
      const content =
        '<p><span>测试延迟跳转</span></p>'.repeat(900) +
        '<h2 id="target"><span>末尾标题</span></h2>'
      window.openPage(content, true)
    })
    const deferred = await page.evaluate(() => {
      const button = document.querySelector('.outline button')
      const missing = !document.getElementById('target')
      button.click()
      return missing
    })
    assert.ok(deferred)
    await page.waitForFunction(() => {
      const target = document.getElementById('target')
      return target && target.getBoundingClientRect().bottom <= innerHeight
    })
    console.log('Jump to an unmounted heading in the tiled viewer passed')
    if (selected) return
  }
  if (selected && !Object.hasOwn(sizes, selected)) throw new Error('Unknown case ' + selected)
  for (const [kind, counts] of Object.entries(sizes)) {
    if (selected && selected !== kind) continue
    // A single large table can exceed 80k DOM nodes before reaching 10k rows.
    // Stop increasing that case when the current note already costs several seconds.
    for (const count of counts) {
      let stop = false
      for (const reading of [false, true]) {
        const opened = await page.evaluate(
          (args) => window.measureOpen(...args),
          [kind, count, reading],
        )
        if (!reading) {
          await page.evaluate(() => window.focusBody())
          await page.keyboard.insertText('已编辑')
        }
        const saved = await page.evaluate((reading) => window.measureSave(reading), reading)
        console.log(JSON.stringify({ kind, count, reading, opened, saved }))
        assert.ok(opened.visible && opened.readyText && saved.tail && saved.edited)
        if (opened.ms > 3500 || saved.ms > 2500 || opened.dom > 75000) stop = true
      }
      if (stop) {
        console.log('Reached the local resource guard for', kind, count)
        break
      }
    }
  }
}

async function compareViewers(page) {
  await page.evaluate(() => {
    window.closePage()
    window.largeBody = window.generateLarge()
  })
  for (const mode of ['normal', 'virtual', 'tile', 'css']) {
    const report = await page.evaluate(async (mode) => {
      const desk = document.querySelector('main')
      const writing = document.createElement('div')
      writing.className = 'writing'
      writing.innerHTML =
        '<div class="page-scroll"><article><div class="lake-root"></div></article></div>'
      desk.append(writing)
      const scroller = writing.querySelector('.page-scroll')
      const root = writing.querySelector('.lake-root')
      const style = document.createElement('style')
      if (mode === 'css') {
        style.textContent =
          '.lake-root ne-p { content-visibility: auto; contain-intrinsic-size: auto 480px; }'
      }
      document.head.append(style)
      const started = performance.now()
      const viewer = window.Doc.createOpenViewer(root, {
        scrollNode: () => scroller,
        typography: 'classic',
        defaultFontsize: 16,
        virtualRendering: mode === 'virtual',
        tileRendering: mode === 'tile',
        cardLazyInit: mode === 'tile',
        image: { lazyLoad: true },
      })
      viewer.setDocument('text/lake', window.largeBody)
      const frame = () => new Promise((resolve) => requestAnimationFrame(resolve))
      await frame()
      await frame()
      const first = root.querySelector('ne-p')
      const visible = first?.getBoundingClientRect().height
      const ms = Math.round(performance.now() - started)
      const paragraphs = root.querySelectorAll('ne-p').length
      const tail = viewer.getDocument('text/plain').includes('NOTE_LAST_6281')
      const parent = first?.parentElement?.className
      viewer.destroy()
      writing.remove()
      style.remove()
      await frame()
      return { mode, visible, ms, paragraphs, tail, parent }
    }, mode)
    console.log(JSON.stringify(report))
    assert.ok(report.visible && report.tail)
  }
}

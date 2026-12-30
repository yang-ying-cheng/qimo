// WebKit harness. All responses are local and the IPC stub never opens the user's database.
import { webkit } from 'playwright'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'

const browser = await webkit.launch({ headless: true })
const origin = 'http://qimo.test'
const external = new Set()
const errors = []
const image = await readFile('tests/fixtures/note-512.png')

async function localPage() {
  const page = await browser.newPage({ viewport: { width: 1220, height: 810 } })
  page.setDefaultTimeout(7000)
  page.on('pageerror', (error) => errors.push(error.message))
  page.on('console', (msg) => {
    if (msg.type() === 'error') console.log('WebKit:', msg.text().slice(0, 180))
  })
  await page.route('**/*', (route) => {
    const url = new URL(route.request().url())
    if (url.origin !== origin) {
      external.add(url.origin)
      return route.abort()
    }
    if (url.pathname.startsWith('/sample/')) {
      return route.fulfill({ contentType: 'image/png', body: image })
    }
    const path = join('dist', url.pathname === '/' ? 'index.html' : url.pathname)
    return route.fulfill({ path })
  })
  await page.addInitScript(() => {
    const doc = {
      id: 1,
      baseId: 1,
      title: '离线测试',
      parentId: null,
      lastOpenedAt: null,
    }
    window.__TAURI_INTERNALS__ = {
      async invoke(name, args) {
        if (name === 'load_workspace')
          return {
            books: [{ id: 1, name: '测试' }],
            docs: [doc],
            baseId: 1,
            activeId: 1,
            ancestors: [doc],
          }
        if (name === 'load_document')
          return { content: localStorage.getItem('body') || '', tag: null, published: !!localStorage.getItem('published') }
        if (name === 'publish_document') return localStorage.setItem('published', 'yes')
        if (name === 'mark_opened') return
        if (name === 'save_document') {
          localStorage.setItem('body', args.content)
          return
        }
        throw new Error(name)
      },
    }
  })
  await page.goto(origin)
  await page.locator('.ne-engine[contenteditable=true]').first().waitFor()
  return page
}

try {
  const page = await localPage()
  assert.equal(await page.locator('iframe').count(), 0)
  const runtime = await page.evaluate(() => ({
    version: window.React.version,
    scripts: Array.from(
      document.scripts,
      (script) => new URL(script.src, location.href).pathname,
    ).filter((path) => /\/(?:react(?:-dom)?\.min|doc\.umd)\.js$/.test(path)),
  }))
  assert.deepEqual(runtime, {
    version: '18.2.0',
    scripts: [
      '/lake/vendor/react.min.js',
      '/lake/vendor/react-dom.min.js',
      '/lake/runtime/doc.umd.js',
    ],
  })
  await page.locator('.ne-ui-toolbar').first().waitFor()
  await page.locator('.ne-engine').first().click()
  await page.keyboard.insertText('笔记正文验证')
  await page.waitForFunction(() => localStorage.getItem('body')?.includes('笔记正文验证'))
  await page.getByRole('button', { name: '发布', exact: true }).click()
  await page.waitForFunction(
    () =>
      document.querySelector('.lake-root')?.textContent.includes('笔记正文验证') &&
      !document.querySelector('.ne-engine[contenteditable=true]'),
  )
  await page.reload()
  await page.getByText('笔记正文验证', { exact: true }).first().waitFor()
  console.log('Direct editor, toolbar, typing, save, reading and reload passed')
  await page.close()

  if (process.argv.includes('--images')) {
    // Generate one native Lake document, then open that identical snapshot in every run.
    const seed = await localPage()
    const fixture = await seed.evaluate(() => {
      const root = document.createElement('div')
      document.body.append(root)
      const editor = window.Doc.createOpenEditor(root, {
        image: { lazyLoad: true, isCaptureImageURL: () => false },
      })
      const html = Array.from(
        { length: 200 },
        (_, i) =>
          '<h2>标题 ' +
          i +
          '</h2><p><img src="' +
          location.origin +
          '/sample/' +
          i +
          '.png" width="480" height="480" /></p>',
      ).join('')
      editor.setDocument('text/html', html)
      return editor.getDocument('text/lake', { includeMeta: true })
    })
    await seed.close()
    console.log('fixture', fixture.length, fixture.slice(0, 520))
    for (const mode of ['default', 'lazy', 'tile', 'virtual']) {
      const p = await localPage()
      const urls = new Set()
      p.on('request', (r) => {
        if (r.url().includes('/sample/')) urls.add(r.url())
      })
      const result = await p.evaluate(
        async ({ mode, fixture }) => {
          const holder = document.createElement('div')
          holder.style.cssText =
            'position:fixed;inset:0;z-index:9000;background:white;overflow:auto'
          document.body.append(holder)
          const root = document.createElement('div')
          holder.append(root)
          const options = {
            scrollNode: () => holder,
            image: {
              lazyLoad: mode !== 'default',
              isCaptureImageURL: () => false,
              useOriginSrc: () => true,
            },
            cardLazyInit: mode === 'tile',
            tileRendering: mode === 'tile',
            virtualRendering: mode === 'virtual',
          }
          const editor = window.Doc.createOpenEditor(root, options)
          editor.setDocument('text/lake', fixture)
          await new Promise((resolve) => setTimeout(resolve, 1500))
          const lake = editor.getDocument('text/lake', { includeMeta: true })
          return {
            headingsInFile: (lake.match(/<h2\b/g) || []).length,
            imageElements: root.querySelectorAll('img').length,
            headingElements: root.querySelectorAll('ne-h2').length,
            scrollHeight: holder.scrollHeight,
          }
        },
        { mode, fixture },
      )
      const paths = new Set([...urls].map((url) => new URL(url).pathname))
      console.log(mode, result, {
        uniqueImages: paths.size,
        requests: urls.size,
        first: [...urls].slice(0, 2),
      })
      assert.equal(result.headingsInFile, 200)
      assert.ok(paths.size > 0)
      await p.close()
    }
  }
  assert.deepEqual([...external], [])
  assert.deepEqual(errors, [])
} finally {
  await browser.close()
}

import { readFile } from 'node:fs/promises'
import { extname, join } from 'node:path'
import { build } from 'vite'

export const origin = 'http://qimo.test'
const mime = { '.css': 'text/css', '.js': 'text/javascript', '.html': 'text/html' }

// Serve an in-memory Vite build or a previous release. Never start a server or
// overwrite dist while another test or native build is using it.
export async function serveApp(page, errors, { baseline, entry } = {}) {
  const files = new Map()
  if (!baseline) {
    const plugin = {
      name: 'lake-test',
      enforce: 'pre',
      load(id) {
        if (id.endsWith('/src/main.ts')) return entry
      },
    }
    const { output } = await build({
      logLevel: 'error',
      build: { write: false },
      plugins: entry ? [plugin] : [],
    })
    for (const file of output) {
      // Include lazy chunks. Even one component resolving an npm runtime would
      // ship a second copy alongside Lake's local scripts.
      if (file.type === 'chunk') {
        for (const id of Object.keys(file.modules)) {
          if (/\/node_modules\/(?:react|react-dom|vue|@vue)\//.test(id))
            throw new Error('Unexpected bundled UI runtime: ' + id)
        }
      }
      files.set('/' + file.fileName, file)
    }
  }
  await page.route('**/*', (route) => {
    const url = new URL(route.request().url())
    if (url.protocol === 'blob:' || url.protocol === 'data:') return route.continue()
    if (url.origin !== origin) {
      errors.push('Unexpected external request ' + url.origin)
      return route.abort()
    }
    const path = url.pathname === '/' ? '/index.html' : url.pathname
    const file = files.get(path)
    if (!file) return route.fulfill({ path: join(baseline || 'public', path) })
    return route.fulfill({ contentType: mime[extname(path)], body: file.code ?? file.source })
  })
}

function mapImageUrls() {
  // Translate only image fetches. The stored note still contains the local app URI.
  const image = HTMLImageElement.prototype
  const descriptor = Object.getOwnPropertyDescriptor(image, 'src')
  const map = (value) => String(value).replace('qimo://localhost/', location.origin + '/')
  Object.defineProperty(image, 'src', {
    ...descriptor,
    set(value) {
      descriptor.set.call(this, map(value))
    },
  })
  const setAttribute = image.setAttribute
  image.setAttribute = function (key, value) {
    setAttribute.call(this, key, key === 'src' ? map(value) : value)
  }
}

// Playwright evaluates the most recently registered route first.
export async function serveImages(page, pattern, requests) {
  const icon = await readFile('tests/fixtures/note-512.png')
  await page.addInitScript(mapImageUrls)
  await page.route(
    (url) =>
      (url.origin === origin || (url.protocol === 'qimo:' && url.host === 'localhost')) &&
      pattern.test(url.pathname),
    (route) => {
      requests?.add(new URL(route.request().url()).pathname)
      return route.fulfill({ contentType: 'image/png', body: icon })
    },
  )
  return icon
}

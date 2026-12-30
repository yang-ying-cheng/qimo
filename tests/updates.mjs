// Exercise update decisions in the production UI without networking, installing
// a native app, or touching a user's database. Notes live in the WebKit context.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { installFixture } from './editor-fixture.mjs'
import { origin, serveApp } from './webkit.mjs'

function installUpdater() {
  const api = window.__TAURI_INTERNALS__
  const invoke = api.invoke
  const callbacks = new Map()
  let callbackId = 0
  window.isTauri = true
  window.calls = []
  window.release = { version: '4.2.0', notes: '新版 <b>离线阅读</b>', size: 4096 }
  api.metadata = { currentWindow: { label: 'main' } }
  api.transformCallback = (listener) => {
    callbacks.set(++callbackId, listener)
    return callbackId
  }
  api.unregisterCallback = (id) => callbacks.delete(id)
  api.invoke = async (name, args = {}) => {
    window.calls.push(name)
    switch (name) {
      case 'plugin:event|listen':
        if (args.event === 'tauri://close-requested')
          window.requestClose = () => callbacks.get(args.handler)({ event: args.event })
        return args.handler
      case 'plugin:window|set_theme':
      case 'plugin:window|destroy':
      case 'sync_shortcut_menu':
      case 'take_opened_folder':
        return
      case 'list_folders':
        return []
      case 'current_version':
        return '4.1.3'
      case 'check_update':
        if (window.holdCheck) await new Promise((resolve) => { window.finishCheck = resolve })
        if (window.checkError) throw Error(window.checkError)
        return window.current ? null : window.release
      case 'download_update': {
        const deliver = callbacks.get(args.onProgress.id)
        window.channelReleased = () => !callbacks.has(args.onProgress.id)
        window.downloadVersion = args.version
        deliver({ index: 0, message: { received: 1024, total: 4096 } })
        return new Promise((resolve, reject) => {
          window.finishDownload = (error) => {
            deliver({ index: 1, end: true })
            window.finishDownload = undefined
            if (error) reject(error)
            else resolve()
          }
        })
      }
      case 'cancel_update':
        window.finishDownload?.('已取消更新')
        if (window.holdCleanup) await new Promise((resolve) => { window.finishCleanup = resolve })
        return
      case 'install_update':
        window.install = { version: args.version, draft: window.writes.at(-1)?.title }
        // Keep the restart pending so a concurrent close request is observable.
        return new Promise(() => {})
      case 'save_document':
        if (window.holdSave) await new Promise((resolve) => { window.finishSave = resolve })
        return invoke(name, args)
      case 'backup_database':
        return new Promise((resolve) => { window.finishBackup = resolve })
      case 'open_url':
        window.lastUrl = args.url
        return
      default:
        return invoke(name, args)
    }
  }
}

const browser = await webkit.launch()
const page = await browser.newPage({ viewport: { width: 1080, height: 720 } })
const errors = []
page.setDefaultTimeout(7000)
page.on('pageerror', (error) => errors.push(error.message))
const button = (name) => page.getByRole('button', { name, exact: true })
const settings = button('打开设置')
const auto = page.getByRole('checkbox', { name: '启动时自动检查更新' })
const check = button('检查更新')
const now = button('立即更新')
const bar = page.getByRole('progressbar', { name: '下载进度' })
const count = (command) => page.evaluate((cmd) => calls.filter((name) => name === cmd).length, command)
const editor = page.locator('.ne-engine[contenteditable=true]:visible')

async function checkLayout(name) {
  const dialog = name === 'about'
    ? page.getByRole('dialog', { name: '设置' })
    : page.locator('.update-dialog')
  for (const size of [{ width: 780, height: 540 }, { width: 1080, height: 720 }]) {
    await page.setViewportSize(size)
    await page.mouse.move(5, 5)
    const box = await dialog.boundingBox()
    assert.ok(box.x >= 0 && box.y >= 0)
    assert.ok(Math.abs(box.x + box.width / 2 - size.width / 2) < 2)
    assert.ok(Math.abs(box.y + box.height / 2 - size.height / 2) < 2)
    assert.ok(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth))
    if (process.env.QIMO_PREVIEWS)
      await page.screenshot({ path: process.env.QIMO_PREVIEWS + '/' + name + '-' + size.width + '.png' })
  }
}

async function start() {
  await page.goto(origin)
  await editor.waitFor()
  await page.clock.fastForward(10_000)
  assert.equal(await count('check_update'), 0)
  await page.clock.fastForward(6_000)
}

async function automaticChecks() {
  await start()
  assert.equal(await count('check_update'), 0)
  assert.equal(await count('current_version'), 0)
  await settings.click()
  await page.getByText(/当前版本\s*4\.1\.3/).waitFor()
  await checkLayout('about')
  assert.equal(await auto.isChecked(), false)
  await auto.check()
  assert.equal(await page.evaluate(() => localStorage.autoUpdate), 'true')
  await start()
  await page.locator('button[data-update=true]').first().waitFor()
  assert.equal(await count('check_update'), 1)
  assert.equal(await count('download_update'), 0)
  assert.equal(await page.getByRole('dialog').count(), 0)
  assert.ok(await page.evaluate(() => Number(localStorage.lastUpdateCheck) > 0))
  await start()
  assert.equal(await count('check_update'), 0)
  await page.clock.fastForward(24 * 60 * 60 * 1000)
  await start()
  await page.waitForFunction(() => calls.includes('check_update'))
  assert.equal(await count('check_update'), 1)
  await settings.click()
  await auto.uncheck()
  await start()
  assert.equal(await count('check_update'), 0)
  console.log('Version, manual opt-in, silent update notice and 24-hour limit passed')
}

async function manualChecks() {
  await settings.click()
  await button('GitHub 项目主页').click()
  const repository = 'https://github.com/yang-ying-cheng/qimo'
  assert.equal(await page.evaluate(() => window.lastUrl), repository)
  await button('查看更新日志').click()
  assert.equal(await page.evaluate(() => window.lastUrl), repository + '/releases')
  await page.evaluate(() => { window.holdCheck = true })
  await check.click()
  assert.ok(await button('正在检查…').isDisabled())
  assert.equal(await count('check_update'), 1)
  // Closing settings during a request must leave the user free to keep typing.
  await page.keyboard.press('Escape')
  await editor.click()
  await page.keyboard.insertText('继续输入')
  await page.evaluate(() => window.finishCheck())
  await page.locator('button[data-update=true]').first().waitFor()
  assert.equal(await page.getByRole('dialog').count(), 0)
  assert.ok(await editor.evaluate((el) => el === document.activeElement))
  assert.match(await editor.innerText(), /继续输入/)
  await settings.click()
  assert.equal(await count('current_version'), 1)
  await check.click()
  // A response arriving during a backup must not open an installation dialog.
  await button('备份数据').click()
  await page.waitForFunction(() => !!window.finishBackup)
  await page.evaluate(() => window.finishCheck())
  await page.locator('.overlay[inert]').getByText('发现新版本 4.2.0').waitFor()
  assert.equal(await now.count(), 0)
  await page.evaluate(() => window.finishBackup(false))
  await check.waitFor()
  await page.evaluate(() => {
    window.holdCheck = false
    window.checkError = '模拟网络不可用'
  })
  await check.click()
  await page.getByText(/模拟网络不可用/).waitFor()
  await page.evaluate(() => {
    window.checkError = ''
    window.current = true
    const save = Storage.prototype.setItem
    Storage.prototype.setItem = function (key, value) {
      if (key === 'lastUpdateCheck') throw new DOMException('Quota exceeded', 'QuotaExceededError')
      save.call(this, key, value)
    }
    window.restoreStorage = () => { Storage.prototype.setItem = save }
  })
  await check.click()
  await page.getByText('已是最新版本').waitFor()
  assert.equal(await count('download_update'), 0)
  await page.evaluate(() => {
    window.restoreStorage()
    window.current = false
  })
  await check.click()
  await page.getByText('新版 <b>离线阅读</b>').waitFor()
  await checkLayout('release')
  await button('稍后更新').click()
  assert.equal(await count('download_update'), 0)
  await check.click()
  await now.click()
  await bar.waitFor()
  await checkLayout('download')
  assert.equal(await bar.evaluate((el) => el.position), 0.25)
  assert.equal(await page.evaluate(() => window.downloadVersion), '4.2.0')
  await button('取消更新').click()
  assert.equal(await count('cancel_update'), 0)
  await button('继续下载').click()
  await page.keyboard.press('Escape')
  await page.evaluate(() => { window.holdCleanup = true })
  await button('停止更新').click()
  await page.waitForFunction(() => !!window.finishCleanup)
  await page.clock.fastForward(200)
  assert.ok(await check.isDisabled())
  assert.ok(await page.locator('.overlay[inert]').isVisible())
  assert.ok(await bar.isVisible())
  assert.equal(await count('install_update'), 0)
  await page.evaluate(() => {
    window.holdCleanup = false
    window.finishCleanup()
  })
  await bar.waitFor({ state: 'detached' })
  await check.waitFor()
  assert.ok(await check.isEnabled())
  assert.equal(await count('cancel_update'), 1)
  assert.equal(await count('install_update'), 0)
  assert.ok(await page.evaluate(() => window.channelReleased()))
  // The final chunk can arrive while the native close request is being confirmed.
  await check.click()
  await now.click()
  await bar.waitFor()
  await page.evaluate(() => window.requestClose())
  await button('停止更新').waitFor()
  await page.evaluate(() => window.finishDownload())
  await button('停止更新').click()
  await check.waitFor()
  assert.equal(await count('cancel_update'), 2)
  assert.equal(await count('plugin:window|destroy'), 0)
  assert.equal(await count('install_update'), 0)
  console.log('Manual check, offline recovery, escaped release notes, progress and cancellation passed')
}

async function install() {
  await check.click()
  await now.click()
  await bar.waitFor()
  await page.evaluate(() => window.finishDownload('模拟签名无效'))
  await page.getByText(/模拟签名无效/).waitFor()
  assert.equal(await count('install_update'), 0)
  await button('重试').click()
  await bar.waitFor()
  const before = await count('save_document')
  // Model an input event delivered after the settings panel became modal.
  await page.evaluate(() => {
    const title = document.querySelector('input.page-title')
    title.value = '仍是草稿'
    title.dispatchEvent(new InputEvent('input', { bubbles: true }))
    window.rejectSave = true
    window.finishDownload()
  })
  await button('重试').waitFor()
  assert.ok((await count('save_document')) > before)
  assert.equal(await count('install_update'), 0)
  assert.equal(await count('cancel_update'), 3)
  await page.evaluate(() => {
    window.rejectSave = false
    window.holdSave = true
  })
  await button('重试').click()
  await bar.waitFor()
  await page.evaluate(() => window.finishDownload())
  await page.waitForFunction(() => !!window.finishSave)
  await page.evaluate(() => window.requestClose())
  await page.getByText('正在保存当前修改…').waitFor()
  assert.equal(await count('install_update'), 0)
  assert.equal(await count('plugin:window|destroy'), 0)
  await page.evaluate(() => window.finishSave())
  await page.waitForFunction(() => !!window.install)
  assert.deepEqual(await page.evaluate(() => window.install), { version: '4.2.0', draft: '仍是草稿' })
  await page.keyboard.press('Escape')
  await page.evaluate(() => window.requestClose())
  await page.clock.fastForward(500)
  await page.getByText('正在安装更新…').waitFor()
  assert.equal(await button('关闭更新').count(), 0)
  assert.equal(await count('plugin:window|destroy'), 0)
  assert.equal(await count('install_update'), 1)
  assert.equal(await count('publish_document'), 0)
  assert.ok(await page.evaluate(() => window.channelReleased()))
  console.log('Download failures, draft save barrier, guarded restart and channel cleanup passed')
}

try {
  await serveApp(page, errors)
  await page.clock.install()
  await page.addInitScript(installFixture, '')
  await page.addInitScript(installUpdater)
  await automaticChecks()
  await manualChecks()
  await install()
  assert.deepEqual(errors, [])
} finally {
  await browser.close()
}

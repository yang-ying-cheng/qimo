import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

const browser = await webkit.launch()
const errors = []
try {
  const page = await browser.newPage()
  page.setDefaultTimeout(3200)
  page.on('pageerror', (error) => errors.push(error.message))
  await serveApp(page, errors, { entry: `
    import { createElement } from 'react'
    import { ReferenceTools } from './components/References'
    import KnowledgeNetwork from './components/KnowledgeNetwork'
    import { currentNote, requestedNote } from './note'
    import { mountLake } from './lake'
    import { linkedElement } from './references'
    import './workspace.css'
    const root = window.ReactDOM.createRoot(document.getElementById('app'))
    const note = { id: 1, title: '当前文档' }
    const other = { id: 2, title: '另一个文档', location: '知识库' }
    const local = { folderId:'local', path:'子目录/a.md', title:'本地', location:'本地文件夹' }
    window.__TAURI_INTERNALS__ = { invoke: async (name,args) => {
      if (name === 'get_references') return {
        origin: '本地笔记', updatedAt: 1798200000000, scanning:false,
        incoming: { total:9, pages:2, page:args.incomingPage,
          entries:[{ target:other, title:other.title, label:args.incomingPage ? '下一批' : '原文', href:'qimo://documents/1' }] },
        outgoing: { total:1, pages:1, page:0,
          entries:[{ target:null, title:'', label:'失效引用', href:'old.md' }] },
      }
      if (name === 'repair_reference') { window.repaired = args; return }
      if (name === 'search_notes') return [other,local].filter(n => n.title.includes(args.query))
      if (name === 'reference_headings') return ['标题']
      if (name === 'reference_preview') return { title: other.title, target: { id:2 }, href:args.href }
      if (name === 'search_preview') return '这是预览'
      throw new Error(name)
    }}
    currentNote.set(note)
    window.ReactDOM.flushSync(() => root.render(createElement(ReferenceTools, { onCreate: async () => ({id:3}), flush:async()=>{} })))
    const el = (name='div') => document.body.appendChild(document.createElement(name))
    const host = el()
    host.className = 'lake-root'
    window.editor = mountLake(host, el(), el(), '<p>前言</p>', false, console.error, () => {})
    window.href = () => linkedElement(host.querySelector('ne-link'))?.href
    window.requested = requestedNote.get
    window.panel = () => {
      const panel = window.ReactDOM.createRoot(el())
      panel.render(createElement(KnowledgeNetwork, {
        source: currentNote.get(), flush: async () => {}, onClose: () => panel.unmount()
      }))
    }
    window.source = () => {
      window.editor.destroy()
      host.remove()
      currentNote.set({ folderId:'local', path:'text.md', title:'源文' })
      const textarea = el('textarea')
      textarea.className = 'markdown-editor'
      textarea.focus()
    }
  ` })
  await page.goto(origin)
  const engine = page.locator('.ne-engine').first()
  await engine.click()
  await page.keyboard.press('Meta+ArrowRight')
  await page.keyboard.type('[[')
  const option = page.getByRole('option').first()
  await option.click()
  await page.waitForFunction(() => document.querySelector('ne-link'))
  assert.equal(await engine.textContent(), '前言另一个文档')
  assert.equal(await page.evaluate(() => window.href()), 'https://qimo.invalid/documents/2')
  assert.match(await page.evaluate(() => window.editor.serialize().content), /href="https:\/\/qimo.invalid\/documents\/2"/)
  const link = page.locator('ne-link')
  await link.hover()
  await page.getByText('这是预览').waitFor()
  await link.click({ modifiers: ['Meta'] })
  assert.equal(await page.evaluate(() => window.requested().mode), 'new')
  await page.evaluate(() => window.source())
  await page.keyboard.type('[[')
  await page.getByRole('option').last().click()
  const source = page.locator('textarea.markdown-editor')
  assert.equal(await source.inputValue(), '[本地](%E5%AD%90%E7%9B%AE%E5%BD%95/a.md)')
  await page.evaluate(() => {
    localStorage.setItem('wikiLinks', 'true')
    window.dispatchEvent(new Event('qimo-insert-link'))
  })
  await page.getByRole('button', { name: '选择标题 另一个文档' }).click()
  await page.getByRole('option', { name: '# 标题' }).click()
  assert.ok((await source.inputValue()).endsWith('[[qimo://documents/2#%E6%A0%87%E9%A2%98|另一个文档 · 标题]]'))
  await page.evaluate(() => window.panel())
  await page.getByText('知识库 · 原文', { exact: true }).waitFor()
  const entry = page.locator('.references .reference-main')
  assert.equal(await entry.evaluate((el) => getComputedStyle(el).borderTopWidth), '0px')
  await entry.hover()
  const open = page.getByRole('button', { name: '在新标签页打开 另一个文档' })
  assert.equal(await open.evaluate((el) => getComputedStyle(el).opacity), '1')
  await open.click()
  assert.deepEqual(await page.evaluate(() => {
    const { target, mode, locate } = window.requested()
    return [target.id, mode, locate.query]
  }), [2, 'new', '原文'])
  await page.evaluate(() => window.panel())
  await page.getByRole('button', { name: '下一页' }).click()
  await page.getByText('知识库 · 下一批').waitFor()
  await page.locator('.network-node.incoming').click()
  await page.locator('.network-info').getByText('另一个文档').waitFor()
  await page.getByRole('button', { name: '以此文档为中心' }).click()
  await page.locator('.network-node.hub').getByText('另一个文档').waitFor()
  await page.getByRole('button', { name: '返回当前文档' }).click()
  await page.getByRole('button', { name: '引用了(1)', exact: true }).click()
  await page.getByText('链接失效 · 点击修复').click()
  await page.getByRole('option').first().click()
  await page.waitForFunction(() => window.repaired)
  assert.equal(await page.evaluate(() => window.repaired.href), 'old.md')
  assert.equal(await page.evaluate(() => window.repaired.to.id), 2)
  await page.evaluate(() => window.panel())
  await page.locator('.network-node.incoming').dblclick()
  assert.equal(await page.evaluate(() => window.requested().mode), 'current')
  await page.getByRole('dialog', { name: '知识网络' }).waitFor({ state: 'hidden' })
  assert.deepEqual(errors, [])
  console.log('Reference insertion, hover, new-tab navigation and Markdown links passed')
} finally {
  await browser.close()
}

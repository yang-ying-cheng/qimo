// Exercise enhanced IPC, the search settings and read-only highlighting in an
// isolated page. All notes, filesystem names and IPC results are synthetic.
import assert from 'node:assert/strict'
import { webkit } from 'playwright'
import { origin, serveApp } from './webkit.mjs'

const entry = `
  import React from 'react'
  import SearchCenter, { SearchSettings } from './components/SearchCenter'
  import { useSearchIndex, markSearch } from './search'
  import './components/WorkspacePanel.css'
  import './workspace.css'
  const roots = [{id:'a',name:'外部资料',path:'/virtual'}]
  const book = {id:1,title:'工作计划',baseId:1,location:'笔记/工作计划',snippet:'测试命中',term:'测试',draft:true}
  const file = {folderId:'a',path:'分组/副本.md',title:'副本',location:'外部资料/分组/副本.md',snippet:'测试内容',term:'测试'}
  window.__TAURI_INTERNALS__ = {
    async invoke(command,args){
      switch(command){
        case 'search_preferences':return {folders:true,history:true,scope:'all',ocr:false,paused:false}
        case 'search_changed':return
        case 'search_status':return {indexed:1,bytes:40000,running:false}
        case 'search_index_control':window.saved=args;return
        case 'search_notes':window.query=args;return args.filter.folderId ? [file] : [book,file]
        case 'search_preview':return '预览文本' + args.note.title
        default:throw Error(command)
      }
    }
  }
  function Root() {
    useSearchIndex(roots)
    return React.createElement('main',null,
      React.createElement('section',{className:'modal search-modal'},React.createElement(SearchCenter,{
        books:[{id:1,name:'笔记'}],folders:roots,baseId:1,onOpen:(...args)=>window.opened=args,onFail:console.error,
      })),
      React.createElement('div',{className:'modal'},React.createElement(SearchSettings)),
    )
  }
  window.ReactDOM.createRoot(document.getElementById('app')).render(React.createElement(Root))
  window.findText = markSearch
`
const browser = await webkit.launch({ headless: true })
const errors = []
try {
  const page = await browser.newPage({ viewport: { width: 1180, height: 860 } })
  page.setDefaultTimeout(4200)
  page.on('pageerror', (error) => errors.push(error.message))
  await serveApp(page, errors, { entry })
  await page.goto(origin)
  const input = page.getByRole('textbox', { name: '搜索全部知识库' })
  await page.getByLabel('搜索范围', { exact: true }).waitFor()
  await input.fill('测试')
  await page.getByText('预览文本工作计划').waitFor()
  assert.equal(await page.locator('.entry').count(), 2)
  await page.getByLabel('搜索范围', { exact: true }).selectOption('folder:a')
  await page.getByText('预览文本副本').waitFor()
  assert.equal(await page.locator('.entry').count(), 1)
  await input.press('Meta+Enter')
  assert.deepEqual(await page.evaluate(() => [window.query.filter.folderId, window.opened[0].path, window.opened[1]]), ['a','分组/副本.md',true])
  await input.clear()
  await page.getByRole('button', { name: '移除搜索记录 测试' }).click()
  assert.equal(await page.locator('.search-history').count(), 0)
  await page.getByLabel('离线识别图片文字').check()
  assert.equal(await page.evaluate(() => window.saved.preferences.ocr), true)
  assert.deepEqual(await page.evaluate(() => {
    const div = document.createElement('div')
    div.innerHTML = '<p>测<b>试</b>命中</p><p>测试</p>'
    const before = div.innerHTML
    document.body.append(div)
    const stop = window.findText({term:'测试'},div)
    const first = document.querySelector('.search-find span').textContent
    document.querySelector('[aria-label="下一个匹配"]').click()
    const next = document.querySelector('.search-find span').textContent
    stop()
    const area = document.createElement('textarea')
    area.value = '测试文字测试'
    document.body.append(area)
    const close = window.findText({term:'测试',occurrence:1},area)
    const result = [first,next,div.innerHTML===before,area.selectionStart,area.selectionEnd]
    close()
    return result
  }), ['1 / 2', '2 / 2', true, 4, 6])
  assert.deepEqual(errors, [])
  console.log('Enhanced search, scope, preview, history, settings, keyboard and text navigation passed')
} finally {
  await browser.close()
}

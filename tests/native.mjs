// Run actual Cocoa + WKWebView + SQLite twice. Only the temporary executable gets
// a test command, a non-persistent web profile and a private database directory.
import { cp, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { execFileSync } from 'node:child_process'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import assert from 'node:assert/strict'
import { checkFolders } from './native-folders.mjs'

if (process.platform !== 'darwin') throw new Error('Requires a logged-in macOS desktop')
const root = await mkdtemp(join(tmpdir(), 'qimo-window-'))
const project = join(root, 'src-tauri')
const data = join(root, 'qa-data')
const target = resolve('src-tauri/target')
const scroll = process.argv.includes('--scroll')
const folders = process.argv.includes('--folders')
const benchmark = scroll || process.argv.includes('--benchmark')
const repetitions = benchmark && process.argv.includes('--repeat') ? 3 : 1
const env = { ...process.env, CARGO_TARGET_DIR: target, QIMO_QA_DIR: data }
try {
  await cp('dist', join(root, 'dist'), { recursive: true })
  for (const path of ['Cargo.toml', 'Cargo.lock', 'build.rs', 'src', 'icons', 'tauri.conf.json']) {
    await cp(join('src-tauri', path), join(project, path), { recursive: true })
  }
  const main = join(project, 'src/main.rs')
  const rust = (await readFile(main, 'utf8'))
    .replace('fn main() {', 'fn main() { STARTED.set(std::time::Instant::now()).unwrap();')
    .replace(
      'let directory = app.path().app_data_dir()?;',
      'let directory = std::path::PathBuf::from(std::env::var("QIMO_QA_DIR")?);',
    )
    .replace('.title("栖墨")', '.title("栖墨 · 隔离测试").incognito(true)')
    .replace('store::load_workspace,', 'qa_report, qa_fill, qa_page, store::load_workspace,')
  assert(!rust.includes('app.path().app_data_dir()'))
  assert(rust.includes('.incognito(true)'))
  await writeFile(main, rust + (await readFile('tests/native-probe.rs', 'utf8')))
  const original = join(project, 'src/images/original.rs')
  const probe = (await readFile(original, 'utf8')).replace(
    'blob.read_at_exact(bytes, offset)?;',
    'blob.read_at_exact(bytes, offset)?; crate::READ_BYTES.fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);',
  )
  assert(probe.includes('crate::READ_BYTES'))
  await writeFile(original, probe)
  // Exercise the real native web view and navigation delegate without an external request.
  const page = join(project, 'src/links/page.rs')
  const site = (await readFile(page, 'utf8'))
    .replace('NSURLRequest, ', '')
    .replace(
      'page.loadRequest(&NSURLRequest::requestWithURL(&url))',
      `page.loadHTMLString_baseURL(&NSString::from_str("<script>document.title = window.__TAURI_INTERNALS__ ? 'shared' : 'private'</script>"), Some(&url))`,
    )
  assert(!site.includes('page.loadRequest(') && site.includes('page.loadHTMLString_baseURL('))
  await writeFile(page, site)
  // Substitute only the OS pickers and the safety-copy directory in this
  // throwaway build. Exercise the actual commands and their app event listeners.
  const backup = join(project, 'src/backup.rs')
  const fixture = 'std::path::PathBuf::from(std::env::var("QIMO_QA_DIR").unwrap())'
  const transfer = (await readFile(backup, 'utf8'))
    .replace(
      'use tauri::{AppHandle, Emitter, Manager, State};',
      'use tauri::{AppHandle, Emitter, State};',
    )
    .replace('use tauri_plugin_dialog::DialogExt;', '')
    .replace(
      /let file = app[\s\S]*?let path = file\.into_path\(\).*?;/,
      'let path = ' + fixture + '.join("qa.db");',
    )
    .replace(
      /let file = app[\s\S]*?let safety_copy =/,
      'let directory = ' + fixture + '; let source=directory.join("qa.db"); let safety_copy =',
    )
  assert(!transfer.includes('app_data_dir()') && !transfer.includes('.dialog()'))
  await writeFile(backup, transfer)
  const exporter = join(project, 'src/export.rs')
  const isolatedExport = (await readFile(exporter, 'utf8'))
    .replace('use tauri_plugin_dialog::DialogExt;', '')
    .replace(/(pub async fn export_book\(\s*)app: AppHandle,/, '$1_app: AppHandle,')
    .replace(/let Some\(folder\) = app[\s\S]*?let parent = folder\.into_path\(\).*?;/, 'let parent = ' + fixture + ';')
  assert(!isolatedExport.includes('blocking_pick_folder') && isolatedExport.includes('QIMO_QA_DIR'))
  await writeFile(exporter, isolatedExport)
  const batchExport = join(project, 'src/export/batch.rs')
  const isolatedBatch = (await readFile(batchExport, 'utf8'))
    .replace('app: &AppHandle,', '_app: &AppHandle,')
    .replace('use tauri_plugin_dialog::DialogExt;', '')
    .replace(/let Some\(folder\) = app[\s\S]*?let parent = folder\.into_path\(\).*?;/, 'let parent = ' + fixture + ';')
  assert(!isolatedBatch.includes('blocking_pick_folder') && isolatedBatch.includes('QIMO_QA_DIR'))
  await writeFile(batchExport, isolatedBatch)
  const documentExport = join(project, 'src/export/document.rs')
  const isolatedDocument = (await readFile(documentExport, 'utf8'))
    .replace('use tauri_plugin_dialog::DialogExt;', '')
    .replace(
      /let Some\(file\) = app[\s\S]*?let mut path = file\.into_path\(\).*?;/,
      'let mut path = ' + fixture + '.join(format!("{label}.{extension}"));',
    )
  assert(!isolatedDocument.includes('blocking_save_file') && isolatedDocument.includes('QIMO_QA_DIR'))
  await writeFile(documentExport, isolatedDocument)
  const config = join(project, 'tauri.conf.json')
  const json = JSON.parse(await readFile(config, 'utf8'))
  json.identifier = 'app.qimo.isolated-test'
  await writeFile(config, JSON.stringify(json))
  // Different embedded scripts must not share a cached test executable.
  const testName = folders ? 'qimo-folder-test' : 'qimo-window-test'
  const manifest = join(project, 'Cargo.toml')
  await writeFile(
    manifest,
    (await readFile(manifest, 'utf8')).replace('name = "qimo"', `name = "${testName}"`),
  )
  const html = join(root, 'dist/index.html')
  await writeFile(
    html,
    (await readFile(html, 'utf8')).replace(
      '</body>',
      (benchmark ? '<script defer src="/window-bench.js"></script>' : '') +
        (scroll ? '<script defer src="/window-scroll.js"></script>' : '') +
        '<script defer src="/window.js"></script></body>',
    ),
  )
  if (benchmark) await cp('tests/window-bench.js', join(root, 'dist/window-bench.js'))
  if (scroll) {
    const scale = process.argv.includes('--large') ? 2 : 1
    await writeFile(
      join(root, 'dist/window-scroll.js'),
      `window.scrollImageScale = ${scale}\n` + (await readFile('tests/window-scroll.js', 'utf8')),
    )
  }
  await cp(folders ? 'tests/window-folders.js' : 'tests/window.js', join(root, 'dist/window.js'))
  await cp('tests/fixtures/note-512.png', join(root, 'dist/screenshot.png'))
  execFileSync(
    'cargo',
    ['build', '--release', '--features', 'tauri/custom-protocol', '--manifest-path', manifest],
    { env, stdio: 'inherit' },
  )
  if (folders) await checkFolders(root, data, join(target, 'release', testName))
  for (let run = 0; !folders && run < repetitions; run++) {
    if (run) await rm(data, { recursive: true })
    console.log('Isolated run', run + 1)
    for (const phase of ['created', 'reopened']) {
      const start = performance.now()
      const result = execFileSync(join(target, 'release/qimo-window-test'), [], {
        env,
        encoding: 'utf8',
        timeout: scroll ? 60000 : benchmark ? 180000 : 35000,
        killSignal: 'SIGKILL',
        stdio: ['ignore', 'pipe', 'inherit'],
      })
      console.log(result.trim(), Math.round(performance.now() - start) + ' ms total')
      assert.match(result, new RegExp('QIMO-QA ' + phase + '$', 'm'))
      assert.doesNotMatch(result, /QIMO-QA FAIL/)
      const files = await readdir(data)
      if (!benchmark) {
        assert.equal(files.filter((file) => file.endsWith('.zip')).length, 1)
        assert(!files.some((file) => /^\.qimo-(export|document)-/.test(file)))
        assert(!files.includes('PDF.pdf'), '已取消的 PDF 不应写入目标路径')
        const markdown = await readFile(join(data, 'Markdown.md'), 'utf8')
        assert.match(markdown, /^# 窗口验证\n/)
        assert.match(markdown, /本地窗口正文/)
        assert.match(markdown, /Markdown\.assets\/images\/1\.png/)
        assert.deepEqual(
          await readFile(join(data, 'Markdown.assets/images/1.png')),
          await readFile('tests/fixtures/note-512.png'),
        )
      }
      assert(
        files.includes('qa.db') && files.some((file) => file.startsWith('栖墨-恢复前-')),
      )
    }
  }
} finally {
  await rm(root, { recursive: true, force: true })
}

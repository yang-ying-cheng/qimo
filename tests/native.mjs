// Run actual Cocoa + WKWebView + SQLite twice. Only the temporary executable gets
// a test command, a non-persistent web profile and a private database directory.
import { cp, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { execFileSync } from 'node:child_process'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import assert from 'node:assert/strict'

if (process.platform !== 'darwin') throw new Error('Requires a logged-in macOS desktop')
const root = await mkdtemp(join(tmpdir(), 'qimo-window-'))
const project = join(root, 'src-tauri')
const data = join(root, 'qa-data')
const target = resolve('src-tauri/target')
const benchmark = process.argv.includes('--benchmark')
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
    .replace('store::load_workspace,', 'qa_report, qa_fill, store::load_workspace,')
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
  const config = join(project, 'tauri.conf.json')
  const json = JSON.parse(await readFile(config, 'utf8'))
  json.identifier = 'app.qimo.isolated-test'
  await writeFile(config, JSON.stringify(json))
  const manifest = join(project, 'Cargo.toml')
  await writeFile(
    manifest,
    (await readFile(manifest, 'utf8'))
      .replace('name = "qimo"', 'name = "qimo-window-test"')
      .replace('[dependencies]', '[dependencies]\nobjc2 = "0.6"'),
  )
  const html = join(root, 'dist/index.html')
  await writeFile(
    html,
    (await readFile(html, 'utf8')).replace(
      '</body>',
      (benchmark ? '<script defer src="/window-bench.js"></script>' : '') +
        '<script defer src="/window.js"></script></body>',
    ),
  )
  if (benchmark) await cp('tests/window-bench.js', join(root, 'dist/window-bench.js'))
  await cp('tests/window.js', join(root, 'dist/window.js'))
  await cp('tests/fixtures/note-512.png', join(root, 'dist/screenshot.png'))
  execFileSync(
    'cargo',
    ['build', '--release', '--features', 'tauri/custom-protocol', '--manifest-path', manifest],
    { env, stdio: 'inherit' },
  )
  for (let run = 0; run < repetitions; run++) {
    if (run) await rm(data, { recursive: true })
    console.log('Isolated run', run + 1)
    for (const phase of ['created', 'reopened']) {
      const start = performance.now()
      const result = execFileSync(join(target, 'release/qimo-window-test'), [], {
        env,
        encoding: 'utf8',
        timeout: benchmark ? 180000 : 35000,
        killSignal: 'SIGKILL',
        stdio: ['ignore', 'pipe', 'inherit'],
      })
      console.log(result.trim(), Math.round(performance.now() - start) + ' ms total')
      assert.match(result, new RegExp('QIMO-QA ' + phase + '$', 'm'))
      assert.doesNotMatch(result, /QIMO-QA FAIL/)
      const files = await readdir(data)
      assert(
        files.includes('qa.db') && files.some((file) => file.startsWith('栖墨-恢复前-')),
      )
    }
  }
} finally {
  await rm(root, { recursive: true, force: true })
}

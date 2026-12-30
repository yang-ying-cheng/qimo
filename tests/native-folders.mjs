// Use Launch Services with a uniquely identified test app, an ephemeral
// WKWebView profile and a database path required by the throwaway binary.
import assert from 'node:assert/strict'
import { cp, mkdir, readFile, rename, rm, stat, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { execFileSync } from 'node:child_process'
import { setTimeout as delay } from 'node:timers/promises'

export async function checkFolders(root, data, binary) {
  const bundle = join(root, 'QimoFolderTest.app')
  const contents = join(bundle, 'Contents')
  await mkdir(join(contents, 'MacOS'), { recursive: true })
  await cp(binary, join(contents, 'MacOS/qimo-window-test'))
  const plist = (await readFile('src-tauri/Info.plist', 'utf8')).replace('</dict>\n</plist>', `
    <key>CFBundleIdentifier</key><string>app.qimo.folders.t${process.pid}</string>
    <key>CFBundleName</key><string>QimoFolderTest</string>
    <key>CFBundleExecutable</key><string>qimo-window-test</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    </dict></plist>`)
  assert(plist.includes('app.qimo.folders.t'))
  await writeFile(join(contents, 'Info.plist'), plist)
  execFileSync('codesign', ['--force', '--sign', '-', bundle])
  const source = join(root, '本地手记')
  const second = join(root, '临时目录')
  const note = join(source, '子目录/笔记.md')
  await mkdir(join(source, '子目录'), { recursive: true })
  await mkdir(second)
  await cp('tests/fixtures/note-512.png', join(source, '图 片.png'))
  await writeFile(join(source, 'ignored.txt'), 'ignore')
  await writeFile(join(second, '项目.MD'), '## 热启动')
  // Compare the complete source, including noncanonical Markdown delimiters,
  // escapes, reference definitions, whitespace, BOM and line endings.
  const original = [
    '\uFEFF---',
    'title: "手记"',
    '---',
    '',
    '# 原文件',
    '',
    '![照片](../图%20片.png "原图")',
    '',
    '保留 __粗体__、_斜体_ 以及 [参考][guide]。',
    '',
    '[guide]: https://example.invalid/guide?q=a%20b "资料"',
    '',
    '~~~js',
    'const value = "**原样**"',
    '~~~',
    '',
    '1. 一级条目',
    '   * 二级条目',
    '2. 同级条目',
    '',
    '> 外层引用',
    '> > 内层引用',
    '',
    '| 行 | 列 |',
    '|:-- | --:|',
    '| 1  | 2  |',
    '',
    '最后一段',
    '',
  ].join('\r\n')
  await writeFile(note, original)
  const before = await stat(note, { bigint: true })
  const output = join(root, 'folder.log')
  const errors = join(root, 'stderr.log')
  await writeFile(output, '')
  await writeFile(errors, '')
  const wait = async (stage) => {
    const start = Date.now()
    for (;;) {
      const text = await readFile(output, 'utf8')
      if (text.includes('QIMO-QA FAIL') || Date.now() - start > 20000) {
        throw new Error(stage + '\n' + text + '\n' + (await readFile(errors, 'utf8')).slice(-800))
      }
      if (text.includes('QIMO-QA ' + stage)) return
      await delay(60)
    }
  }
  execFileSync('open', ['-n', '-a', bundle, '--env', 'QIMO_QA_DIR=' + data,
    '--stdout', output, '--stderr', errors, source])
  await wait('unmodified')
  const after = await stat(note, { bigint: true })
  assert.equal(after.ino, before.ino, 'Switching views replaced the Markdown file')
  assert.equal(after.mtimeNs, before.mtimeNs, 'Switching views touched the Markdown file')
  assert.equal(await readFile(note, 'utf8'), original)
  // This event lets the window know it can begin editing after the stat check.
  await writeFile(join(source, '新增.md'), 'new')
  await wait('saved')
  const saved = original.replace('最后一段', '最后一段原地编辑与源码修改')
  assert.equal(await readFile(note, 'utf8'), saved)
  const external = saved.replace('原文件', '外部修改')
  await writeFile(note + '.tmp', external)
  await rename(note + '.tmp', note)
  await wait('refreshed')
  await rm(join(source, '新增.md'))
  await wait('hot')
  execFileSync('open', ['-a', bundle, second])
  await wait('converted')
  assert.equal(await readFile(note, 'utf8'), external)
  const pasted = await readFile(join(second, '项目.MD'), 'utf8')
  const asset = pasted.match(/!\[[^\]]*\]\((assets\/[a-f0-9]{64}\.png)\)/)
  assert(asset && pasted.includes('热启动'), pasted)
  assert.deepEqual(await readFile(join(second, asset[1])), await readFile('tests/fixtures/note-512.png'))
  assert.deepEqual(JSON.parse(await readFile(join(data, 'folders.json'), 'utf8')).length, 1)
  console.log((await readFile(output, 'utf8')).trim())
}

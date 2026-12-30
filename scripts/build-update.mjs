// Prepare the files for a future GitHub Release. Never tags, uploads or installs.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const {
  TAURI_SIGNING_PRIVATE_KEY: key,
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password,
  ...env
} = process.env
const useKeychain = process.argv[3] === '--keychain'
assert(process.platform === 'darwin' && process.arch === 'arm64', '请在 Apple 芯片 Mac 上运行')
assert(
  process.argv.length === (useKeychain ? 4 : 3),
  '用法：node scripts/build-update.mjs <更新说明.txt> [--keychain]',
)
assert(useKeychain || key, '请明确指定 --keychain 或设置 TAURI_SIGNING_PRIVATE_KEY')
const notes = readFileSync(process.argv[2], 'utf8').trim()
assert(notes && Buffer.byteLength(notes) <= 8000, '更新说明应为 1 到 8000 字节的纯文本')

function git(...args) {
  return execFileSync('git', args, { cwd: root, env, encoding: 'utf8' }).trim()
}

assert(!git('status', '--porcelain', '--untracked-files=no'), '请先确认发布提交，工作区有未提交的修改')
assert(!git('ls-files', '-ci', '--exclude-standard'), '存在被 Git 跟踪的忽略文件，请先核实')
assert(!/^120000 /m.test(git('ls-files', '--stage', '--', 'public')), '请移除公开资源中的符号链接')
const release = join(root, 'release')
mkdirSync(release, { recursive: true })
const work = mkdtempSync(join(release, '.update-'))
const source = join(work, 'source')
const read = (name) => readFileSync(join(source, name), 'utf8')
const json = (name) => JSON.parse(read(name))

function run(command, args, options = {}) {
  execFileSync(command, args, { cwd: source, env, stdio: 'inherit', ...options })
}

function signingEnv() {
  let secret = key
  if (useKeychain) {
    const args = ['find-generic-password', '-s', 'app.qimo.desktop.updater', '-a', 'release', '-w']
    try {
      secret = execFileSync('/usr/bin/security', args, { env, encoding: 'utf8' }).trim()
    } catch {
      throw new Error('未能从钥匙串读取栖墨更新签名密钥')
    }
  }
  assert(secret, '更新签名密钥为空')
  return {
    ...env,
    TAURI_SIGNING_PRIVATE_KEY: secret,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: useKeychain ? '' : password,
  }
}

// Verify with the same crate and version as the updater, without another CLI
// dependency. Only public material reaches this disposable offline helper.
function verify(archive, signature, publicKey, version) {
  const verifier = read('src-tauri/Cargo.lock').match(/^name = "minisign-verify"\nversion = "([\d.]+)"/m)
  assert(verifier, '缺少更新验签依赖')
  mkdirSync(join(work, 'src'))
  writeFileSync(join(work, 'Cargo.toml'), `[package]
name = "qimo-check-update"
version = "0.0.0"
edition = "2021"
[dependencies]
minisign-verify = "=${verifier[1]}"
`)
  writeFileSync(join(work, 'src/main.rs'), `use minisign_verify::{PublicKey, Signature};
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let pk = PublicKey::from_file("public.key").unwrap();
    let sig = Signature::from_file("update.sig").unwrap();
    pk.verify(&std::fs::read(&args[1]).unwrap(), &sig, false).expect("更新包签名验证失败");
    let version = sig.trusted_comment().split('\\t').find_map(|s| s.strip_prefix("version:"));
    assert_eq!(version, Some(args[2].as_str()), "签名中的版本不匹配");
}
`)
  writeFileSync(join(work, 'public.key'), Buffer.from(publicKey, 'base64'))
  writeFileSync(join(work, 'update.sig'), Buffer.from(signature, 'base64'))
  run('cargo', ['run', '--offline', '--quiet', '--', archive, version], { cwd: work })
}

try {
  // Vite copies every file in public, including ignored files in a working tree.
  git('checkout-index', '--all', `--prefix=${source}/`)
  const { version, productName, plugins } = json('src-tauri/tauri.conf.json')
  const lock = json('package-lock.json')
  assert(/^\d+\.\d+\.\d+$/.test(version), '需要正式版版本号')
  assert(plugins?.updater?.pubkey && plugins.updater.requireSignedVersion, '请配置公钥与版本签名校验')
  for (const value of [json('package.json').version, lock.version, lock.packages[''].version]) {
    assert.equal(value, version, '前端版本号不一致')
  }
  for (const file of ['Cargo.toml', 'Cargo.lock']) {
    const manifest = read(`src-tauri/${file}`)
    assert(manifest.includes(`name = "qimo"\nversion = "${version}"`), '原生版本号不一致')
  }
  const output = join(release, `update-v${version}`)
  assert(!existsSync(output), `请先核实已有产物 ${output}`)
  const target = 'aarch64-apple-darwin'
  const cli = join(source, 'node_modules/.bin/tauri')
  const config = JSON.stringify({
    bundle: {
      createUpdaterArtifacts: true,
      macOS: { signingIdentity: env.APPLE_SIGNING_IDENTITY || '-' },
    },
  })
  env.CARGO_TARGET_DIR = join(work, 'target')
  env.CARGO_NET_OFFLINE = 'true'
  run('npm', [
    'ci', '--offline', '--ignore-scripts', '--no-fund', '--no-audit',
    '--registry=https://registry.npmjs.org', '--replace-registry-host=always',
  ])
  run(cli, ['build', '--ci', '--target', target, '--no-bundle', '--', '--locked'])
  const bundleArgs = ['bundle', '--ci', '--target', target, '--bundles', 'app', '--config', config]
  run(cli, bundleArgs, { env: signingEnv() })

  const app = join(env.CARGO_TARGET_DIR, target, 'release/bundle/macos', `${productName}.app`)
  const archive = `${app}.tar.gz`
  const signature = readFileSync(`${archive}.sig`, 'utf8').trim()
  const size = statSync(archive).size
  assert(size > 0 && size <= 64 * 1024 * 1024, '更新包大小不在客户端允许范围内')
  run('codesign', ['--verify', '--deep', '--strict', app])
  verify(archive, signature, plugins.updater.pubkey, version)

  const assets = join(work, 'assets')
  mkdirSync(assets)
  const base = `Qimo-${version}-macOS-arm64`
  const file = `${base}.app.tar.gz`
  const url = `https://github.com/yang-ying-cheng/qimo/releases/download/v${version}/${file}`
  const manifest = { version, notes, platforms: { 'darwin-aarch64': { url, signature, size } } }
  const zip = join(assets, `${base}.zip`)
  run('ditto', ['-c', '-k', '--norsrc', '--noextattr', '--noacl', '--keepParent', app, zip])
  renameSync(archive, join(assets, file))
  renameSync(`${archive}.sig`, join(assets, `${file}.sig`))
  writeFileSync(join(assets, 'latest.json'), JSON.stringify(manifest, null, 2) + '\n')
  renameSync(assets, output)
  console.log(`已在本地生成并验签，尚未发布。\n${output}`)
} finally {
  rmSync(work, { recursive: true, force: true })
}

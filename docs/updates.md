# 栖墨应用内更新

「设置 → 关于栖墨」显示当前版本。点击「检查更新」会访问 GitHub，发现新版本时可以查看更新说明并选择「立即更新」。尚无此入口的旧版需要从 [GitHub Release](https://github.com/yang-ying-cheng/qimo/releases/latest) 手动下载一次 v0.1.7 或更新版本的 ZIP，解压后将栖墨移到「应用程序」。

- 自动检查默认关闭。开启后，栖墨会在启动约 15 秒后检查，每 24 小时最多自动检查一次。发现新版本时，设置图标会出现红点。检查过程不会上传笔记、图片或附件。
- 下载时可以取消。安装前会校验更新包签名和版本，等待草稿或本地文件保存完成。保存失败、文件有冲突或资料库正在写入时会停止安装。未发布的修改仍是草稿。
- 安装时请保持应用运行。替换应用后栖墨会自动重启。应用更新不会主动复制或替换资料库。若新版本涉及资料库格式升级，请先阅读该版本的升级说明并备份。

## 准备正式版安装包

仅在已确定发版的 Apple 芯片 Mac 上运行。脚本读取已提交的版本配置，使用隔离目录构建，跳过未跟踪和已忽略的本地文件。它不会改版本、提交、打标签、上传文件或安装应用。

1. 确认待发布提交、各处版本号和 `src-tauri/tauri.conf.json` 中的更新公钥。保管好对应的私钥和加密备份，勿写入项目、日志或更新说明。已有客户端只信任内置公钥。
2. 准备好 Xcode 命令行工具、Node.js、npm 和 Rust。依赖缓存不全时，先联网运行下面两条命令。

   ```sh
   npm ci --ignore-scripts --registry=https://registry.npmjs.org --replace-registry-host=always
   cargo fetch --locked --manifest-path src-tauri/Cargo.toml --target aarch64-apple-darwin
   ```

3. 在仓库外准备 UTF-8 纯文本更新说明，最多 8000 字节。确认内容可公开后，选择一种签名方式。

   - 使用 macOS 钥匙串时，显式传入 `--keychain`。脚本仅在打包阶段读取服务 `app.qimo.desktop.updater`、账户 `release` 对应的签名密钥。

     ```sh
     node scripts/build-update.mjs /path/to/notes.txt --keychain
     ```

   - 使用仓库外的密钥文件时，通过环境变量传递绝对路径。密钥有密码时，另由安全的凭据工具提供 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`。

     ```sh
     TAURI_SIGNING_PRIVATE_KEY=/path/to/qimo.key node scripts/build-update.mjs /path/to/notes.txt
     ```

脚本调用 [Tauri 官方更新打包工具](https://v2.tauri.app/plugin/updater/)，再用客户端同版本的验签库核对更新包、签名和版本。更新包上限为 64 MiB。未设置 `APPLE_SIGNING_IDENTITY` 时，应用使用本地临时签名，未经过 Apple 公证。

## 检查发布附件

验签成功后，`release/update-vX.Y.Z/` 中会有手动安装包 `.zip`、应用内更新包 `.app.tar.gz`、签名 `.sig` 和 `latest.json`。发布时按原文件名将这四个文件上传到对应的 `vX.Y.Z` 草稿。核对安装包、版本和签名后再发布为最新正式版。发布后检查 [固定更新地址](https://github.com/yang-ying-cheng/qimo/releases/latest/download/latest.json) 和清单中的更新包均可下载。使用独立测试资料库验证升级、重启和草稿恢复。

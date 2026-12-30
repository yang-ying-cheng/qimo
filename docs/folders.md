# 本地文件夹与导入性能记录

本机采用 Apple M1、16 GiB 内存。以下测试均使用独立临时目录、合成文档和隔离资料库。每项测试的内存口径不同，不能相加推算整台 Mac 的内存使用量。

| 场景 | 观测结果 | 覆盖范围 |
| --- | --- | --- |
| 单层 10 万个空 Markdown 文件 | 首次枚举、排序和返回首批 500 项用时 79.99 ms，Rust 测试进程内存从 3.6 增到 10.3 MiB | 原生优化构建中的目录读取，不含界面通信 |
| 同一大目录随机跳页 200 次 | 中位数 0.083 ms，P95 为 0.132 ms | 目录没有发生变化，复用排序后的文件名 |
| WebKit 模拟单层 10 万项 | 1240 × 800 窗口首屏渲染 31 行，滚动时观察到最多 39 行。跳到末尾只增发一次请求，偏移量 99500 | 模拟目录接口，使用真实侧栏组件 |
| 100 个目录合计 1 万篇笔记导入 | 从启动导入进程到提交完成用时 13.11 秒，子进程峰值 RSS 为 23.3 MiB | 开发构建，每篇约 650 字节、8 个文档内链及 1 张相同本地图片，入库仅存 1 份图片。未计入网络下载和桌面窗口 |

目录只在展开时读取。前端按可见区域请求文件名和保留页面，收起目录后释放子树。Rust 只缓存超过 500 项的已排序目录，最多 8 个目录、合计 10 万个文件名。单个更大的目录可以独占缓存，实际内存随最宽目录和文件名长度变化。只监视当前根目录，短时间大量事件会合并，切换文件夹时清理目录缓存。

导入时，单独的进程分批解析文档，临时快照写入磁盘，资源取回后再开始写库。大型图片和附件会占用临时磁盘空间。文档和资源目录的索引随文件数增长。包含大量不同大图或远程地址的真实知识库，耗时还取决于磁盘空间、图片体积和网络速度。

## 本地 Markdown 编辑

打开文档时默认渲染只读预览。点击「编辑」或按 `E` 后，才将当前文档转换成语雀编辑器内容。编辑时保留打开时的 Markdown 和编辑器规范化后的初始内容，以段落标识比对改动。没有变化的段落直接取原文，图片加载产生的尺寸变化不触发磁盘写入。保存沿用原文件的版本校验和原子替换，写入应答不会重新创建编辑器或改变光标。转换开销取决于当前文档的长度，不随整个目录中的笔记数量增长。

源码和富文本共用同一份文件。切换前会等待中文输入和图片写入结束，并保存最新内容。遇到外部修改冲突会停止写入。打开文件夹不在知识库数据库中保存正文或图片。新图片按内容摘要命名，放在 Markdown 同级的 `assets/` 目录。

## 复测

在项目根目录运行下列命令。WebKit 用例使用 Playwright。原生用例要求 macOS 桌面，使用独立测试标识，临时构建没有个人资料库路径。

```sh
npm run build
node tests/folders.mjs
node tests/native.mjs --folders
cd src-tauri
cargo test markdown::editor
cargo test --release folders::tests::wide_folder_benchmark -- --ignored --nocapture
cargo test --release watcher_detects_nested_files_atomic_replacement_and_removal -- --ignored
cargo test --release markdown_web_download_follows_checked_redirects_and_stores_only_once -- --ignored
cargo build
QIMO_FOLDER_TEST_EXE="$PWD/target/debug/qimo" cargo test folder_worker_benchmark -- --ignored --nocapture
```

原生窗口测试使用 macOS Launch Services 把文件夹交给冷启动和已运行的隔离程序，覆盖嵌套目录、本地图片预览、回写原文件、外部原子替换、增删文件、移除入口和转为可编辑知识库。网络图片用例通过回环地址模拟下载和重定向，不依赖公网图片服务。

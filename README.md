<p align="center">
  <img src="./public/icon.png" width="80" alt="栖墨的纸鸟图标">
</p>

<h1 align="center">栖墨 · Qimo</h1>

<p align="center"><strong>在 Mac 上离线写作，把笔记和原图留在本机。</strong></p>

<p align="center">
  <a href="https://github.com/yang-ying-cheng/qimo/releases/latest"><strong>下载最新版（macOS · Apple 芯片）</strong></a>
</p>

栖墨是一款面向 macOS 的个人知识库。你可以用多级目录整理笔记，在同一篇文档里写文字、插图片、排表格，也可以用一个关键词找回散落在不同知识库里的内容。日常使用无需登录，断网也能编辑、阅读和搜索。

> **本项目仅供个人学习与研究，禁止商用。** 栖墨是独立的个人项目，与语雀官方无隶属关系。授权范围见 [LICENSE](./LICENSE)。

![栖墨编辑界面，左侧是展开的文档树，中间是含表格和清单的笔记，右侧是章节大纲](./docs/screenshots/workspace.png)

## 项目来源与致谢

栖墨的知识库、文档树和写作界面参考了[语雀](https://www.yuque.com/)。感谢 [Entity-Now/yuque-rich-text](https://github.com/Entity-Now/yuque-rich-text) 分享在 Vue 3 中接入语雀富文本编辑器的实现，为栖墨提供了接入参考。

栖墨实际使用的是 **语雀 Lake 1.71.0**。编辑时调用 `createOpenEditor`，阅读时调用 `createOpenViewer`。两者都直接挂载到桌面应用的本地页面中，无需打开语雀网页或登录语雀账号。接入代码见 [lake.ts](./src/lake.ts) 和 [LakePage.vue](./src/components/LakePage.vue)。
如有侵权，请联系：y2689615085@gmail.com

栖墨使用 **Tauri 2、Vue 3 和 TypeScript** 构建桌面界面，由 **Rust 和 SQLite** 负责本地存储、全文搜索、原图管理及备份恢复。目前不提供语雀账号同步、云端备份或多人协作。

## 功能与界面

以下截图使用演示数据，在本地 WebKit 中截取。点击图片可查看大图。

### 创建知识库，整理文档

第一次打开时，给知识库起个名字就可以开始写。比如在「城市漫步」里新建「沿河找书店」，再把访谈提纲、路线图和口述记录放到它下面。拖动文档可以调整顺序和层级。

| 首次使用 | 切换与管理知识库 | 新建子文档 |
| :---: | :---: | :---: |
| [![新建知识库或从备份恢复](./docs/screenshots/start.png)](./docs/screenshots/start.png) | [![切换、排序或重命名知识库](./docs/screenshots/libraries.png)](./docs/screenshots/libraries.png) | [![从文档菜单新建子文档或重命名](./docs/screenshots/tree.png)](./docs/screenshots/tree.png) |

### 写作与排版

在正文中输入 `/` 打开插入菜单，可以添加图片、表格、代码块和公式。输入 `##` 再按空格就能创建二级标题。栖墨会自动保存修改，也可以按 `⌘ S` 手动保存。

按 `⌥ ⌘ /` 查看快捷键和 Markdown 输入方式。点击按键组合即可改键，带锁的系统快捷键只供查阅。

| 用斜杠插入内容 | 查看与自定义快捷键 |
| :---: | :---: |
| [![访谈提纲中的斜杠插入菜单](./docs/screenshots/insert.png)](./docs/screenshots/insert.png) | [![插入类快捷键和对应的 Markdown 语法](./docs/screenshots/shortcuts.png)](./docs/screenshots/shortcuts.png) |

### 阅读与看图

点击「完成」进入阅读模式，按 `⇧ ⌘ O` 显示章节大纲，点击标题跳到对应段落。外观可选浅色、深色或跟随系统。

图片可以从本机选择、拖入或直接粘贴。阅读时单击图片，编辑时双击图片，即可缩放、拖动或查看原图。

| 深色阅读模式 | 图片预览与原图 |
| :---: | :---: |
| [![收起侧栏后的深色阅读界面与章节大纲](./docs/screenshots/reading.png)](./docs/screenshots/reading.png) | [![查看纸鸟图标的预览、缩放和原图选项](./docs/screenshots/image.jpg)](./docs/screenshots/image.jpg) |

### 搜索与替换

记得「书店」却忘了放在哪个知识库？按 `⌘ K` 搜索所有知识库的标题和正文。结果会标出关键词，并显示文档路径和匹配片段。只想修改眼前这篇笔记时，在编辑器里按 `⇧ ⌘ F` 即可查找和替换。

| 跨知识库搜索「书店」 | 在当前文档中替换为「书铺」 |
| :---: | :---: |
| [![跨知识库的标题与正文搜索结果](./docs/screenshots/search.png)](./docs/screenshots/search.png) | [![当前文档内的两处匹配以及逐个和全部替换按钮](./docs/screenshots/find-replace.png)](./docs/screenshots/find-replace.png) |

### 找回最近读过或误删的文档

「最近访问」按打开时间列出文档。误删的文档可以从回收站恢复，原来的父文档已不存在时，会恢复到知识库根目录。**彻底删除后无法从回收站找回。**

| 最近访问 | 回收站 |
| :---: | :---: |
| [![最近访问的文档、路径和时间](./docs/screenshots/recent.png)](./docs/screenshots/recent.png) | [![从回收站恢复文档或彻底删除](./docs/screenshots/trash.png)](./docs/screenshots/trash.png) |

### 备份与迁移

在「设置 → 备份数据」中导出一个 `.db` 文件，就能带走全部知识库、文档、原图和回收站内容。换 Mac 时，可以在首次使用页面选择「从备份恢复」。

**恢复会替换当前资料库。** 栖墨会先校验备份，并为当前数据创建安全副本。建议把备份另存到其他磁盘。

| 外观与备份设置 | 恢复前的确认提示 |
| :---: | :---: |
| [![设置面板中的外观、快捷键与本地数据](./docs/screenshots/settings.png)](./docs/screenshots/settings.png) | [![恢复时替换全部资料的确认提示](./docs/screenshots/restore.png)](./docs/screenshots/restore.png) |

## 在 macOS 上从源码运行

准备好 Xcode 命令行工具、Node.js、npm 和 Rust。首次安装依赖和编译时需要联网。

开发版会打开本机已有的栖墨资料库。如果已经在使用栖墨，请先备份数据并退出应用。

```sh
git clone https://github.com/yang-ying-cheng/qimo.git
cd qimo
npm ci
npm run tauri -- dev
```

如需构建本地应用，请在项目根目录执行以下命令。

```sh
npm run tauri -- build --bundles app
```

## 使用许可与第三方资源

栖墨的原创代码和资源采用 [PolyForm Noncommercial 1.0.0](./LICENSE)。未经另行授权，请勿出售栖墨、将其集成到商业产品中，或用它提供收费服务。

语雀 Lake、第三方脚本、字体和图标的权利归各自权利人所有。栖墨的许可证不授予这些资源的使用或再分发权。Lake 及部分配套资源的再分发授权尚未核实。

已收录的声明见 [CodeMirror、KaTeX 和 mhchem](./public/lake/runtime/licenses/) 及 [React](./public/lake/vendor/React-LICENSE.txt)。样式、字体和图标的来源见[资源索引](./public/lake/styles/sources.json)。

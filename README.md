# FileMindMap

[![CI](https://github.com/azens/filemindmap/actions/workflows/ci.yml/badge.svg)](https://github.com/azens/filemindmap/actions/workflows/ci.yml)
[![Release](https://github.com/azens/filemindmap/actions/workflows/release.yml/badge.svg)](https://github.com/azens/filemindmap/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

把文件夹投影成一张思维导图。纯 Rust（eframe/egui），单二进制，无 Electron。备注编辑器用内嵌 WKWebView 承载 CodeMirror 6。

文件系统是唯一事实来源——不拥有、不改名、不移动任何文件，图只是阅读层。

## 运行

```bash
cargo run --release -- ~/某个目录
```

产物：`target/release/filemindmap`（macOS arm64 约 16MB）。

## 逐层展开

**默认只展开根这一层**。点一下文件夹展开它的直接子项，再点收起；每个展开过的目录会缓存住，不会重复读盘。想看多深就点多深，一次只前进一层。

未展开的文件夹右侧是 `›`；展开后变成灰底角标里的子项数。

## 自动更新

内置文件监听（`notify`，递归监听根目录）。磁盘上有新增/删除/改名时，300ms 防抖后只重扫**已经展开过**的那一层，没展开的目录不动。顶部「◉ 自动更新」可以关掉。

重扫会保留已展开的子树，不会把你点开的层级收回去。

## 主题

右上角三档：`⌂` 跟随系统 / `☀` 亮色 / `☾` 暗色。切换即时生效，自绘的画布配色和 egui 控件配色一起换。

## 交互

字体走 macOS 系统字体：拉丁用 **SF Pro**（`/System/Library/Fonts/SFNS.ttf`），中文用 **苹方**（扫描 `AssetsV2` 里带哈希的 `PingFang.ttc`），等宽用 **SF Mono**。找不到就依次退到冬青黑体、STHeiti、Arial Unicode。Windows / Linux 上保持 egui 自带字体。

窗口没有系统标题栏：工具栏直接占据标题栏位置，左侧留出红黄绿按钮的空间，空白处可拖动窗口。进入全屏时系统自动隐藏这三个按钮，工具栏随之前移。

| 操作 | 效果 |
|---|---|
| 右键节点 | 主题化菜单：备注、打开、在访达中显示 |
| ⌘E | 编辑选中节点的备注 |
| ⌘Y | 用系统 Quick Look 打开当前预览 |
| 单击文件夹 | 展开 / 收起一层（保持该节点在屏幕原位） |
| 单击文件 | 选中 |
| 双击节点 | 用系统默认程序打开 |
| **空格** | 预览选中项；预览开着时再按一次关闭 |
| Esc | 关闭预览 |
| **滚轮 / 双指捏合** | **以指针为中心缩放**（8%–600%），卡片、文字、图标、连线、描边按同一比例缩放 |
| 拖拽画布 / 横向滚动 | 平移 |

## 卡片信息密度

卡片宽度由内容决定（98–320px），高度 22px、行距 4px，四边留白 7px——密度对齐 macOS 列表视图。一行说清一个文件，靠形状和颜色代替文字：

- **图标按类型不同**：文件夹是实心块，图片是山峰，代码是 `<>`，表格是网格，文档是三条横线，音视频是播放三角
- **颜色就是类型**：图片青绿、文档蓝、表格绿、PDF 红、代码紫、媒体橙，同一套色贯穿图标
- **一级分支各自一色**，子孙继承，连线同色
- **角标汇总数**：文件夹右侧胶囊显示子项数
- **元信息靠右对齐**：`6.3K · 2分`（大小 · 相对时间），不占第二行

## 备注

右键任意节点 →「添加备注…」（或选中后按 ⌘E），弹出一个 CodeMirror 6 编辑器（Markdown 语法高亮、行号、自动括号、搜索面板）。输入即保存（500ms 防抖），Esc 或 ⌘↵ 关闭。

备注不写进被浏览的目录，存在 `~/.filemindmap/notes.json`，key 是文件的绝对路径。有备注的节点右上角有个琥珀色小圆点。

编辑器是嵌在窗口里的 WKWebView（`wry`），CM6 打包成单文件 JS，用 `include_str!` 编进二进制——不需要联网，也没有额外运行时。

```bash
cd web && npm install && npm run build   # 改过 web/src 之后重新打包
```

## 预览

预览框固定在画布**右上角**，高度随内容向下生长（最多到画布底部，超出则内部滚动），右下角可拖拽调整宽高。

- 图片：png / jpg / gif / webp / bmp / ico，最长边压到 2400px
- 文本：md / txt / rs / json / toml / yaml / py / go / js / sql … 前 500 行
- 其它（PDF、Office、视频封面）：走 macOS Quick Look（`qlmanage -t`）
- 目录：子文件夹数、文件数、直接内容合计

全部在后台线程加载，不阻塞 UI。

## 结构

```
src/
├── tree.rs     按需扫描。children: Option<Vec<Node>> —— None 未加载，Some([]) 空目录。
│               rescan() 重读一层并保留已展开的子树。含文件类型分类与单元测试。
├── layout.rs   右向布局。后序遍历算子树高度（含分组框留白），父节点纵向居中于子项组；
│               展开的文件夹用圆角容器框住直接子项（根节点不框）。
├── watcher.rs  notify 递归监听 + 事件防抖，产出"需要重扫的目录"。
├── notes.rs    备注存储（~/.filemindmap/notes.json）。
web/
├── editor.html 备注面板外壳（HTML + CSS）
├── src/main.js CM6 编辑器与 IPC 桥
└── dist/       esbuild 产物，被 include_str! 编进二进制
├── preview.rs  后台加载预览，mpsc 回传。
└── main.rs     主题调色板、图标绘制、卡片绘制、交互、跨平台打开。
```

## 调试开关

```bash
FMM_DUMP=1 ./filemindmap ~/dir                  # 只打印树与布局坐标，不开窗口
FMM_THEME=dark ./filemindmap ~/dir              # 指定主题 dark|light|system
FMM_ZOOM=1.0 ./filemindmap ~/dir                # 指定初始缩放（不自动适配）
FMM_OPEN_NOTE=~/dir/a.md ./filemindmap ~/dir    # 启动即打开该节点的备注编辑器
FMM_SELFTEST=1 FMM_OPEN_NOTE=... ./filemindmap  # 注入一段文本走完整的保存链路
FMM_PREVIEW=~/dir/note.md ./filemindmap ~/dir   # 启动即打开该文件预览
```

## 测试

```bash
cargo test --release
```

## 构建与发布

流水线在 `.github/workflows/`：

**CI**（push 到 main / PR）跑三件事：
1. 重建 `web/dist/editor.js` 并与仓库里的比对——编辑器脚本是 `include_str!` 编进二进制的，产物和源码脱节会导致「本地能编译但跑的是旧编辑器」
2. `cargo fmt --check`、`cargo clippy --all-targets -D warnings`、`cargo test`
3. 构建并跑一次 `FMM_DUMP=1` 冒烟测试

**Release**（推 `v*` 标签，或手动触发）：
- 分别构建 `aarch64-apple-darwin` 与 `x86_64-apple-darwin`，用 `lipo` 合成通用二进制
- 组装 `.app`（带 `Info.plist`、临时签名），打成 zip 与 dmg
- 生成 `SHA256SUMS.txt`，发布到 GitHub Release

```bash
git tag v0.1.0 && git push origin v0.1.0
```

发布产物未用开发者证书签名，首次打开会被 Gatekeeper 拦一次：

```bash
xattr -dr com.apple.quarantine /Applications/FileMindMap.app
```

本地构建要改前端时：

```bash
cd web && npm install && npm run build && cd .. && cargo build --release
```

覆盖：默认只展开一层、expand 幂等、深层定位、重扫保留子树、目录优先排序。

## 已知限制

- 备注编辑器是模态全屏浮层：打开时画布不可交互。
- WebView 与 egui 的坐标系在 macOS 上有几十点竖向偏移（随窗口初始化时机变化），用四周留白吸收，不做像素级贴合。
- 备注绑定绝对路径，文件改名或移动后失联。
- 每层最多 120 项，超出只在状态栏提示，没有「加载更多」。
- 主题选择不持久化，重启回默认（跟随系统）。
- Quick Look 依赖 macOS；Windows / Linux 上退化为元信息卡片。
- 未签名，首次打开需在「隐私与安全性」里放行。
- 苹方是 76MB 的 TTC，整份读进内存（egui 需要完整字节），常驻占用偏高。
- 从终端直接运行二进制时，窗口首次点击只用于激活，不透传。

## 下一步

1. 模糊搜索：输入关键字高亮命中节点并自动展开路径。
2. 主题与窗口位置持久化（`eframe` 的 persistence）。
3. 导出 PNG / SVG / markmap 可读的缩进 Markdown。
4. 打包 `.app` / `.exe`（cargo-bundle），顺手解决未签名问题。
5. 相册网格：图片多的目录并成缩略图墙，而不是长列表。
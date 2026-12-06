# FileMindMap

[![CI](https://github.com/azens/filemindmap/actions/workflows/ci.yml/badge.svg)](https://github.com/azens/filemindmap/actions/workflows/ci.yml)
[![Release](https://github.com/azens/filemindmap/actions/workflows/release.yml/badge.svg)](https://github.com/azens/filemindmap/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

把文件夹投影成一张思维导图。纯 Rust（eframe/egui），单二进制，无 Electron、WebView 或 Node.js 运行时。内置原生 Markdown、纯文本和代码编辑器。

图是文件系统的投影，不改名、不移动文件；只有在文件编辑器里明确保存时才写入原文件。节点备注独立保存。

## 运行

```bash
cargo run --release -- ~/某个目录
```

产物：`target/release/filemindmap`。

不带目录参数启动可恢复最近工作区，例如 `cargo run --release`。参见[重启恢复](#重启恢复)。

## 逐层展开

**默认只展开根这一层**。点一下文件夹展开它的直接子项，再点收起；每个展开过的目录会缓存住，不会重复读盘。想看多深就点多深，一次只前进一层。

未展开的文件夹右侧是 `›`；展开后变成灰底角标里的子项数。

## 自动更新

内置文件监听（`notify`，递归监听根目录）。磁盘上有新增/删除/改名时，300ms 防抖后只重扫**已经展开过**的那一层，没展开的目录不动。「设置 → 文件与扫描 → 自动更新」可以关掉，底部状态栏显示当前模式。

重扫会保留已展开的子树，不会把你点开的层级收回去。

## 快速定位文件

点击工具栏「快速打开」或按 Ctrl/Cmd+P，可以直接找到尚未展开或被显示上限省略的文件。

1. 输入文件名或相对路径，按子串匹配，忽略大小写；空查询显示文件列表。
2. 用 ↑/↓ 选择，Enter 打开，Esc 或「取消」返回。中文组合输入期间，候选确认不会误打开文件。
3. 文件会在工作区中打开，导图展开并定位其路径。若导图与文档共用标签组，文档优先显示，切回导图即可看到目标。

每次打开对话框都会在后台重新索引当前根目录。默认跳过隐藏项，不跟随目录内的符号链接；显示前 100 个匹配结果，导图的每层显示上限不限制搜索范围。同一次对话框不会实时发现新文件，关闭后重新打开可刷新索引；文件在选择前被删除时会显示错误，不会打开空文档。

## 工作台与设置

默认采用莫兰迪低饱和淡彩手绘风格：雾蓝、鼠尾草绿、灰粉、淡薰衣草、浅沙与灰青分支卡片，暗色使用对应的深灰彩色。保留稳定双笔触与清晰的系统字体；主操作采用柔和雾蓝，文字和选中描边保持深浅对比。设置中可切换「手绘」与沿用 [shadcn/ui Neutral 视觉语言](https://ui.shadcn.com/docs/theming)的「简约」风格。两者均为原生 egui，不引入 React 或 WebView。

顶部只保留「打开」「快速打开」「更多」「设置」。点击「打开」输入文件夹路径；重扫、收起、编辑选中文件和备注收在「更多」中，原有右键菜单和快捷键仍可用。

「设置」或 Ctrl/Cmd+, 统一管理界面风格、明暗、界面缩放、自动更新、隐藏文件、每目录数量和编辑器显示。风格与明暗独立：新配置默认「手绘 + 系统」，也可手动选择「亮色」或「暗色」；已有明确的明暗选择会保留。风格、明暗、字号和自动换行即时应用并跨重启恢复；旧配置无需手动迁移。关闭设置返回原编辑器，Esc 不穿透关闭文档。

[手绘亮色](docs/screenshots/handdrawn-light-headless.png) · [手绘暗色](docs/screenshots/handdrawn-dark-headless.png) · [风格与明暗设置](docs/screenshots/handdrawn-settings-headless.png)。均为实际 App 的无窗口渲染，非原生窗口截图。

底部状态栏显示当前路径、已加载节点数、更新模式和界面缩放；窄窗口优先保留必要内容。长路径与错误可通过「详情」查看全文和复制目录路径，快捷键说明也在此处。配置保存失败另有恢复操作，不被常规状态覆盖。

设计参考和结构选型见[工作台设计研究](docs/design/workbench-redesign.md)。

简约风格参考：[暗色工作台](docs/screenshots/workbench-dark-headless.png) · [亮色工作台](docs/screenshots/workbench-light-headless.png) · [统一设置](docs/screenshots/workbench-settings-headless.png)为实际 App 原始 headless 渲染；[窄屏高 DPI](docs/screenshots/workbench-narrow-2x-headless.png)为按 App 实际主题清屏色合成的 headless 图。均非原生窗口截图。

[亮色文档预览](docs/screenshots/theme-light-preview-headless.png) · [亮色代码编辑](docs/screenshots/theme-light-editor-headless.png) · [暗色文档预览](docs/screenshots/theme-dark-preview-headless.png) · [暗色代码编辑](docs/screenshots/theme-dark-editor-headless.png)。这些原始渲染的内容区由 App 自行绘制不透明主题底色，不以额外亮色合成背景掩盖透明问题。

## 交互

字体优先使用系统字体：macOS 使用 SF Pro、SF Mono 和中文回退字体；Windows 从系统字体目录读取 Segoe UI、Consolas、微软雅黑等；Linux 优先通过 fontconfig 查找字体，再尝试常见字体路径。保留 egui 内置回退，并内置现代单色 Noto Emoji 回退（[SIL OFL 许可证](assets/fonts/OFL-NotoEmoji.txt)）；中文显示仍需要系统安装中文字体。界面按逻辑点布局，适配系统 DPI，可在统一设置中选择 80%–200% 界面缩放；编辑器字号与导图缩放独立。

窗口没有系统标题栏：工具栏直接占据标题栏位置，左侧留出红黄绿按钮的空间。进入全屏时系统自动隐藏这三个按钮，工具栏随之前移。

| 操作 | 效果 |
|---|---|
| 右键节点 | 主题化菜单：编辑文件、备注、用默认程序打开、打开原始目录 |
| Ctrl/Cmd+P | [快速定位文件](#快速定位文件) |
| Ctrl/Cmd+, | 打开统一设置 |
| Ctrl/Cmd+E | 编辑选中节点的备注 |
| Ctrl/Cmd+O | 在内置编辑器中编辑选中文件 |
| Ctrl/Cmd+S | 保存当前编辑文件或备注 |
| Ctrl/Cmd+F | 查找；可展开替换栏 |
| Ctrl/Cmd+Y | 用系统 Quick Look 打开当前预览 |
| 单击文件夹 | 展开 / 收起一层（保持该节点在屏幕原位） |
| 单击文件 | 选中 |
| 左键双击目录 | 将该目录作为根目录展示 |
| 左键双击文件 | 仅选中，不自动打开；右键「打开原始目录」进入系统文件管理器 |
| 面包屑目录 | 切换到对应父目录；长路径可横向滚动 |
| 后退 / 前进、Alt+← / Alt+→ | 返回本次会话访问过的工作区；编辑文本时不抢占方向键 |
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

右键任意节点 →「添加备注…」（或选中后按 Ctrl/Cmd+E），在工作区中打开原生 Markdown 备注标签。输入即保存（500ms 防抖）；Esc、Ctrl/Cmd+Enter 或标签关闭按钮会先保存，再关闭当前备注。保存失败会保留编辑器并显示错误。
备注存在 `~/.filemindmap/notes.json`，不写进被浏览的目录。有备注的节点右上角有个琥珀色小圆点。

## 目录导航与未保存内容

双击目录、面包屑和「打开」共用导航历史。新目录读取成功后才切换；目录缺失或读取失败时，保留当前工作区及历史位置并显示错误。后退后访问新目录会清除前进分支；历史仅在本次会话保留。

切换根目录不关闭已打开的文件或备注，也不重建分栏布局。未保存文本和撤销仍保留；保存仍针对原文档，不会写进同名的新目录文件。退出时仍须处理未保存文档。

## 文件移动后的关联恢复

监听器收到可靠的重命名路径对时，会迁移文件或目录子树的备注、打开标签和导航路径，保留未保存文本及编辑身份。同一批中顺序明确的 `A → B → C` 会组合到最终位置；循环、分支、重叠或中间路径被复用时不自动迁移，保留原关联并提示恢复。不同系统的外部移动通知并不总能配对；不凭同名或相同内容猜测归属，无法确认时保留原备注。

监听关闭、跨重启或移动通知不完整时，可通过「更多 → 重新关联文件…」，选择已保存的备注原路径（或输入打开标签的原路径），再指定现有目标路径。这只修改关联，不移动文件、不修改正文。原路径仍存在（可证明是同一目录项的大小写别名除外）、目标不存在、类型不匹配、目标已有关联或备注存储失败时，拒绝迁移并显示错误；原备注与缓冲区保留。目标路径不能包含 `..`，以免跨越符号链接后改变含义。损坏或被外部修改的备注库不会被静默覆盖；修复后重启重新载入。

## 文件编辑

右键 Markdown、纯文本或代码节点选择「编辑文件…」，或选中文件后点击「更多 → 编辑文件」/ 按 Ctrl/Cmd+O。文件以 UTF-8 读取，非 UTF-8 文件显示读取错误，不会当作空文档覆盖。

编辑器使用 egui `TextEdit` 与 `egui_extras/syntect`，按文件扩展名选择语法高亮，支持撤销/重做、查找与全部替换、换行切换及字号调整。文件需按 Ctrl/Cmd+S 或点击「保存」才写入；关闭未保存文件时可选择保存、放弃或取消。保存前检查磁盘内容是否已被外部修改，发现冲突时保留缓冲区并拒绝覆盖。

文件和备注先完整暂存到同目录并同步，再替换原文件；暂存失败不会截断旧内容。保存保留原有权限，符号链接沿用其目标，拒绝绕过只读设置；Unix 上保留所属用户/组，无法保留时拒绝替换。替换前检查外部修改，但这不是针对任意外部写入者的排他锁。

这是源码编辑器，不是 Markdown 所见即所得编辑器。目前没有行号栏、括号辅助、代码补全、诊断或折叠；不面向超大文件编辑。

## 工作区布局

工作区由 `egui_tiles` 管理，思维导图、预览、每份文件和备注都是独立面板：

默认只显示导图，打开文档后与导图并排显示。预览面板随内容按需创建，导图与预览的初始宽度为 **2:1**；关闭预览会移除面板并回收区域，不保留空标签或空白分栏。再次打开恢复 2:1，重启恢复时也不会还原没有内容的预览面板。

- 拖动标签到另一组标签栏，可以合并分组、调整标签顺序。
- 拖动标签到目标区域的边缘，可以上下或左右拆分工作区。
- 拖动面板之间的分隔线，可以调整各区域尺寸。
- 多份文件和备注可以并排显示，也可以放在同一组标签中切换；切换和重排保留编辑内容及撤销历史。
- 重名文件和备注的标签显示可区分的路径；重新打开同一路径会复用原标签和未保存内容，并恢复编辑焦点。

所有面板由 egui 统一布局、绘制和裁剪，拖拽时无需隐藏编辑器，也没有原生子窗口遮挡问题。

### 重启恢复

不带目录参数启动时，会恢复上次的根目录、面板拆分和尺寸、标签顺序、活动标签、打开的文件/备注及界面缩放。显式传入目录时，用该目录创建新的文档工作区，但保留全局显示与扫描偏好。

布局变化停止 500ms 后自动保存工作区；正常退出时，在关闭文档前记录标签。取消关窗不会提前删除其他标签。文件正文仍需明确保存，备注仍独立自动保存；工作区配置不保存未提交正文。

配置位于 macOS/Linux 的 `~/.filemindmap/session.json`，Windows 的 `%USERPROFILE%\.filemindmap\session.json`，不会写入项目目录。配置损坏或无法保存时，界面提供「重试保存工作区」和「备份并重置配置」；退出时也可选择不保存工作区，但仍需处理原文件的未保存更改。重置前会保留原配置备份。

失效的根目录和文件标签会保留并显示错误，不会静默切换到其他目录或创建空文件。找回文件后可重试读取。未保存正文、撤销历史、导图展开/平移/导图缩放和预览内容不跨重启恢复。

[恢复后的工作区截图](docs/screenshots/session-restored-workspace-headless.png) · [窄屏与高 DPI 截图](docs/screenshots/session-restored-narrow-2x-headless.png)。两者均为真实 App 的无窗口回归渲染，不是原生窗口截图。

## 预览

预览是可拖拽、拆分和重排的工作区面板。选中节点后按空格加载内容并展开预览；再按空格、Esc 或面板内关闭按钮，同时关闭内容和面板。再次按空格会重新展开；编辑器聚焦时空格仍用于输入。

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
├── workspace.rs 可拖拽拆分、重排的工作区与面板类型。
├── session.rs  工作区配置的原子保存、版本检查与备份重置。
├── session_lifecycle.rs 工作区检查点、退出保护与配置问题提示。
├── editor.rs   原生文档编辑器、语法高亮、查找替换与保存。
├── settings.rs 统一偏好、验证与原生设置界面。
├── workbench.rs 命令栏、信息状态栏及对话层交互。
├── workbench_style.rs 统一明暗主题控件与间距。
├── fonts.rs    跨平台系统字体与中文回退。
├── file_search.rs 后台文件索引、查询与定位准备。
├── quick_open.rs 快速打开对话框、键盘和输入法交互。
├── preview.rs  后台加载预览，mpsc 回传。
└── main.rs     主题调色板、图标绘制、卡片绘制、交互、跨平台打开。
```

## 调试开关

```bash
FMM_DUMP=1 ./filemindmap ~/dir                  # 只打印树与布局坐标，不开窗口
FMM_THEME=dark ./filemindmap ~/dir              # 指定主题 dark|light|system
FMM_ZOOM=1.0 ./filemindmap ~/dir                # 指定初始缩放（不自动适配）
FMM_OPEN_NOTE=~/dir/a.md ./filemindmap ~/dir    # 启动即打开该节点的备注编辑器
FMM_OPEN_FILE=~/dir/a.md ./filemindmap ~/dir    # 启动即编辑实际文件
FMM_PREVIEW=~/dir/note.md ./filemindmap ~/dir   # 启动即打开该文件预览
```

## 测试

```bash
cargo test --release
```

## 构建与发布

流水线在 `.github/workflows/`：

**CI**（push 到 main / PR）在 macOS、Linux 和 Windows 上运行 `cargo fmt --check`、`cargo clippy --all-targets --release -- -D warnings`、`cargo test --release`，再构建并执行 `FMM_DUMP=1` 布局冒烟测试。

三平台 CI 会上传 `ui-<系统>` 产物，保留 14 天。截图来自实际 egui 界面的无窗口渲染，包含原始 RGBA 与标注为 `composited-headless` 的背景合成版本，不代表原生系统窗口或物理输入法验证。

**Release**（推 `v*` 标签，或手动触发）：版本号须与标签源码的 `Cargo.toml` / `Cargo.lock` 一致。从 [GitHub Releases](https://github.com/azens/filemindmap/releases) 下载对应 CPU 的归档，校验同页 `SHA256SUMS.txt` 后解压：

| 平台 / CPU | 产物（`VERSION` 为不带 `v` 的版本号） | 使用 |
|---|---|---|
| macOS Apple Silicon + Intel | `FileMindMap-VERSION-macOS-universal.zip` / `.dmg` | 将通用版 `FileMindMap.app` 放入「应用程序」 |
| Windows x86_64 / ARM64 | `FileMindMap-VERSION-windows-x86_64.zip` / `windows-arm64.zip`（同一文件名前缀） | 运行 `FileMindMap.exe`；不是 MSI 安装器 |
| Linux x86_64 / ARM64 | `FileMindMap-VERSION-linux-x86_64.tar.gz` / `linux-arm64.tar.gz`（同一文件名前缀） | 运行 `./filemindmap`；不是 AppImage |

Windows 使用 MSVC、静态 CRT，仍依赖 Windows 系统组件与图形驱动。Linux 使用 GNU/glibc，以 Ubuntu 24.04 / **glibc 2.39 或更新版本**为发行基线，不适用于旧 glibc 或 Alpine/musl；还需 X11/Wayland 桌面、相应系统库（如 libxkbcommon）与图形驱动（Vulkan/EGL 等）。中文显示需系统中文字体，如 Noto CJK。

Windows/Linux 发布任务在对应 CPU 的原生 runner 上检查 PE/ELF 架构，解压实际归档并执行 `FMM_DUMP=1`；macOS 合成并检查 universal 二进制。无窗口检查不等于物理桌面、显卡、DPI、中文输入法或安装流程已验证。

标签不可移动。补发已有版本时，在 main 的 Release 工作流中指定既有标签；应用始终取该标签源码，不取 main。已发布归档保持原样，只补缺失平台并更新完整校验清单：

```bash
gh workflow run release.yml --ref main -f tag=v0.1.2
```

macOS 仅有临时签名，未用开发者证书签名或公证；Windows 未做 Authenticode 签名，可能出现 SmartScreen 提示。确认下载来源及校验值后，macOS 可在「隐私与安全性」放行，或执行：

```bash
xattr -dr com.apple.quarantine /Applications/FileMindMap.app
```

本地构建：

```bash
cargo build --release
```

覆盖：默认只展开一层、expand 幂等、深层定位、重扫保留子树、目录优先排序。

## 已知限制

- 自动更新开启且收到可靠重命名证据时，备注和打开标签会跟随迁移；未观察到或无法确认的移动需通过「更多 → 重新关联文件…」手动恢复。冲突或持久化失败不会覆盖原数据。
- 每层显示上限默认 24 项，可在统一设置调整至最高 120 项；没有「加载更多」，可通过[快速定位文件](#快速定位文件)访问省略项。
- Windows / Linux 的字体与中文输入法效果需要在对应系统验证；缺少中文字体时请安装 Noto CJK 等字体。
- Quick Look 依赖 macOS；Windows / Linux 上退化为元信息卡片。
- 发布包没有开发者签名；系统安全提示与平台运行依赖见[构建与发布](#构建与发布)。
- 苹方是 76MB 的 TTC，整份读进内存（egui 需要完整字节），常驻占用偏高。
- 从终端直接运行二进制时，窗口首次点击只用于激活，不透传。

## 下一步

1. 模糊匹配与多命中导航。
2. 窗口位置持久化。
3. 导出 PNG / SVG / markmap 可读的缩进 Markdown。
4. Windows 安装器、Linux 桌面集成与开发者签名。
5. 相册网格：图片多的目录并成缩略图墙，而不是长列表。
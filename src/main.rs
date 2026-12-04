#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! FileMindMap — 把文件夹展开成思维导图。
//!
//! 逐层展开：默认只展开根这一层，点一下展开一层，展开结果缓存；
//! 磁盘有变化时由文件监听自动重扫对应目录。

mod layout;
mod notes;
mod preview;
mod tree;
mod watcher;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use eframe::egui;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use layout::{
    BADGE_H, BADGE_SIZE, CORNER, FONT_SIZE, GROUP_CORNER, Graph, ICON_GAP, ICON_W, META_SIZE,
    PAD_L, PAD_R, branch_color,
};
use notes::Notes;
use tree::{Kind, ScanOpts, Scanner};
use watcher::{DEBOUNCE, DirWatcher};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = args
        .first()
        .map(|s| PathBuf::from(expand_tilde(s)))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    // 调试：FMM_DUMP=1 只打印布局，不启动窗口
    if std::env::var("FMM_DUMP").is_ok() {
        let mut sc = Scanner::new(ScanOpts::default());
        match sc.load_root(&root) {
            Ok(t) => {
                let g = layout::build(&t, &HashSet::new());
                for (i, n) in g.nodes.iter().enumerate() {
                    println!(
                        "{i:>2} d{} x={:>7.1} y={:>7.1} w={:>5.1} {:<6} badge={:?} meta={:?} {}",
                        n.depth,
                        n.rect.min.x,
                        n.rect.min.y,
                        n.rect.width(),
                        format!("{:?}", n.kind),
                        n.badge,
                        n.meta,
                        n.path.display()
                    );
                }
            }
            Err(e) => eprintln!("{e}"),
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 880.0])
            .with_min_inner_size([620.0, 400.0])
            .with_title("FileMindMap")
            // 内容延伸到标题栏，标题文字隐藏，只留系统红黄绿
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false),
        ..Default::default()
    };

    eframe::run_native(
        "FileMindMap",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            let mut app = App::new(root);
            app.apply_theme(&cc.egui_ctx);
            // 调试：FMM_PREVIEW=/path/to/file 启动即打开预览
            // 调试：FMM_THEME=dark|light|system
            if let Ok(t) = std::env::var("FMM_THEME") {
                app.theme = match t.as_str() {
                    "dark" => ThemeSel::Dark,
                    "light" => ThemeSel::Light,
                    _ => ThemeSel::System,
                };
                app.apply_theme(&cc.egui_ctx);
            }
            if let Ok(p) = std::env::var("FMM_OPEN_NOTE") {
                app.pending_note = Some(PathBuf::from(p));
            }
            if let Ok(v) = std::env::var("FMM_ZOOM")
                && let Ok(z) = v.parse::<f32>()
            {
                app.zoom = z.clamp(0.08, 6.0);
                app.request_fit = false;
            }
            if let Ok(p) = std::env::var("FMM_PREVIEW") {
                app.selected = Some(PathBuf::from(&p));
                app.open_preview(PathBuf::from(p), &cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}

fn expand_tilde(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return format!("{}/{rest}", home.to_string_lossy());
    }
    s.to_owned()
}

/// 各平台系统字体的候选路径。顺序即回退顺序。
struct FontSet {
    latin: Vec<PathBuf>,
    cjk: Vec<PathBuf>,
    mono: Vec<PathBuf>,
}

fn system_fonts() -> FontSet {
    #[cfg(target_os = "macos")]
    {
        // 苹方藏在 AssetsV2 里（com_apple_MobileAsset_Font7/<hash>.asset/AssetData/），
        // 路径带哈希，系统更新会变，所以扫一遍找。
        let mut cjk: Vec<PathBuf> = Vec::new();
        if let Ok(dir) = std::fs::read_dir("/System/Library/AssetsV2") {
            for entry in dir.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with("com_apple_MobileAsset_Font") {
                    continue;
                }
                cjk.push(entry.path().join("AssetData/PingFang.ttc"));
                if let Ok(subs) = std::fs::read_dir(entry.path()) {
                    for sub in subs.flatten() {
                        cjk.push(sub.path().join("AssetData/PingFang.ttc"));
                    }
                }
            }
        }
        cjk.push(PathBuf::from("/System/Library/Fonts/Hiragino Sans GB.ttc"));
        cjk.push(PathBuf::from("/System/Library/Fonts/STHeiti Light.ttc"));
        cjk.push(PathBuf::from(
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        ));

        FontSet {
            latin: vec![PathBuf::from("/System/Library/Fonts/SFNS.ttf")],
            cjk,
            mono: vec![PathBuf::from("/System/Library/Fonts/SFNSMono.ttf")],
        }
    }
    #[cfg(target_os = "windows")]
    {
        FontSet {
            latin: vec![PathBuf::from(r"C:\Windows\Fonts\segoeui.ttf")],
            cjk: vec![
                PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"),
                PathBuf::from(r"C:\Windows\Fonts\msyh.ttf"),
                PathBuf::from(r"C:\Windows\Fonts\simhei.ttf"),
                PathBuf::from(r"C:\Windows\Fonts\simsun.ttc"),
            ],
            mono: vec![
                PathBuf::from(r"C:\Windows\Fonts\consola.ttf"),
                PathBuf::from(r"C:\Windows\Fonts\cour.ttf"),
            ],
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        FontSet {
            latin: vec![
                PathBuf::from("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
                PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
            ],
            cjk: vec![
                PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
                PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
                PathBuf::from("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc"),
                PathBuf::from("/usr/share/fonts/truetype/arphic/uming.ttc"),
            ],
            mono: vec![
                PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
                PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansMono-Regular.ttf"),
            ],
        }
    }
}

fn first_readable(paths: &[PathBuf]) -> Option<Vec<u8>> {
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let defaults = fonts.families.clone();
    let set = system_fonts();

    let mut latin: Vec<String> = Vec::new();
    if let Some(bytes) = first_readable(&set.latin) {
        fonts.font_data.insert(
            "ui-latin".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        latin.push("ui-latin".to_owned());
    }

    let mut cjk: Vec<String> = Vec::new();
    if let Some(bytes) = first_readable(&set.cjk) {
        eprintln!("[font] cjk <- {} KB", bytes.len() / 1024);
        let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
        fonts.font_data.insert(
            "ui-cjk".to_owned(),
            Arc::new(egui::FontData::from_blob(blob, 0)),
        );
        cjk.push("ui-cjk".to_owned());
    }

    let mut mono: Vec<String> = Vec::new();
    if let Some(bytes) = first_readable(&set.mono) {
        fonts.font_data.insert(
            "ui-mono".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        mono.push("ui-mono".to_owned());
    }

    let merge = |head: Vec<String>, tail: Option<&Vec<String>>| {
        let mut v = head;
        if let Some(t) = tail {
            v.extend(t.iter().cloned());
        }
        v
    };

    fonts.families.insert(
        egui::FontFamily::Proportional,
        merge(
            [latin, cjk.clone()].concat(),
            defaults.get(&egui::FontFamily::Proportional),
        ),
    );
    fonts.families.insert(
        egui::FontFamily::Monospace,
        merge(
            [mono, cjk].concat(),
            defaults.get(&egui::FontFamily::Monospace),
        ),
    );

    ctx.set_fonts(fonts);

    // SF Pro / Segoe UI 的字面比 egui 自带字体小，整体字号上调一档
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (
                egui::TextStyle::Small,
                egui::FontId::new(11.5, egui::FontFamily::Proportional),
            ),
            (
                egui::TextStyle::Body,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            ),
            (
                egui::TextStyle::Button,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            ),
            (
                egui::TextStyle::Heading,
                egui::FontId::new(16.5, egui::FontFamily::Proportional),
            ),
            (
                egui::TextStyle::Monospace,
                egui::FontId::new(12.5, egui::FontFamily::Monospace),
            ),
        ]
        .into();
    });
}

fn wv_rect(x: f32, y: f32, w: f32, h: f32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::LogicalPosition::new(x as f64, y as f64).into(),
        size: wry::dpi::LogicalSize::new(w as f64, h as f64).into(),
    }
}

/// wry 挂到原生视图的坐标系与 egui 内容区不完全对齐（实测有数十点偏移，
/// 且随窗口初始化时机变化）。与其硬猜，不如让 WebView 向内收缩一圈留白
/// 吸收误差，遮罩交给 egui 自己画。
const WV_INSET: (f32, f32) = (44.0, 96.0);

fn wv_bounds(w: f32, h: f32) -> wry::Rect {
    let (ix, iy) = WV_INSET;
    wv_rect(ix, iy, (w - ix * 2.0).max(320.0), (h - iy * 2.0).max(240.0))
}

fn fit_webview(wv: &wry::WebView, w: f32, h: f32) {
    let _ = wv.set_bounds(wv_bounds(w, h));
}

const EDITOR_HTML: &str = include_str!("../web/editor.html");
const EDITOR_JS: &str = include_str!("../web/dist/editor.js");

fn create_editor(
    frame: &eframe::Frame,
    tx: Sender<String>,
    ctx: egui::Context,
) -> Option<wry::WebView> {
    let html = EDITOR_HTML.replace("__BUNDLE__", EDITOR_JS);
    let wv = wry::WebViewBuilder::new()
        .with_transparent(true)
        .with_html(html)
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            let _ = tx.send(req.body().clone());
            ctx.request_repaint();
        })
        .build_as_child(frame)
        .ok()?;
    let _ = wv.set_visible(false);
    Some(wv)
}

fn jstr(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| String::from("\"\""))
}

/// 交给 macOS 原生 Quick Look 面板（其它平台退回默认程序）
fn open_quicklook(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("qlmanage").arg("-p").arg(path).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    open_in_os(path);
}

fn open_in_os(path: &Path) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "windows")]
    let cmd = "explorer";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";

    let _ = Command::new(cmd).arg(path).spawn();
}

// ---------------------------------------------------------------- 主题

#[derive(PartialEq, Eq, Clone, Copy)]
enum ThemeSel {
    System,
    Light,
    Dark,
}

impl ThemeSel {
    fn pref(self) -> egui::ThemePreference {
        match self {
            ThemeSel::System => egui::ThemePreference::System,
            ThemeSel::Light => egui::ThemePreference::Light,
            ThemeSel::Dark => egui::ThemePreference::Dark,
        }
    }
}

struct Palette {
    canvas: Color32,
    dot: Color32,
    node_fill: Color32,
    text: Color32,
    meta: Color32,
    stroke: Color32,
    badge_fill: Color32,
    badge_text: Color32,
    selection: Color32,
    root_text: Color32,
    group_a: f32,
    folder_a: f32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            canvas: Color32::from_rgb(13, 14, 19),
            dot: Color32::from_rgba_unmultiplied(255, 255, 255, 9),
            node_fill: Color32::from_rgb(24, 27, 35),
            text: Color32::from_rgb(230, 235, 245),
            meta: Color32::from_rgb(116, 124, 141),
            stroke: Color32::from_rgb(47, 53, 68),
            badge_fill: Color32::from_rgb(44, 50, 66),
            badge_text: Color32::from_rgb(186, 196, 214),
            selection: Color32::from_rgb(250, 252, 255),
            root_text: Color32::WHITE,
            group_a: 0.10,
            folder_a: 0.16,
        }
    } else {
        Palette {
            canvas: Color32::from_rgb(246, 247, 250),
            dot: Color32::from_rgba_unmultiplied(20, 30, 50, 16),
            node_fill: Color32::WHITE,
            text: Color32::from_rgb(28, 33, 43),
            meta: Color32::from_rgb(136, 144, 160),
            stroke: Color32::from_rgb(214, 219, 229),
            badge_fill: Color32::from_rgb(225, 229, 238),
            badge_text: Color32::from_rgb(66, 76, 96),
            selection: Color32::from_rgb(46, 62, 100),
            root_text: Color32::WHITE,
            group_a: 0.07,
            folder_a: 0.10,
        }
    }
}

fn mix(bg: Color32, fg: Color32, a: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 * (1.0 - a) + y as f32 * a).round() as u8;
    Color32::from_rgb(f(bg.r(), fg.r()), f(bg.g(), fg.g()), f(bg.b(), fg.b()))
}

fn kind_color(kind: Kind) -> Color32 {
    match kind {
        Kind::Folder => Color32::from_rgb(120, 150, 220),
        Kind::Image => Color32::from_rgb(70, 196, 156),
        Kind::Doc => Color32::from_rgb(96, 150, 250),
        Kind::Sheet => Color32::from_rgb(88, 186, 110),
        Kind::Pdf => Color32::from_rgb(232, 96, 96),
        Kind::Code => Color32::from_rgb(176, 126, 234),
        Kind::Media => Color32::from_rgb(238, 162, 88),
        Kind::Text => Color32::from_rgb(142, 156, 180),
        Kind::Other => Color32::from_rgb(128, 136, 152),
    }
}

/// 统一外框 + 类型符号，靠形状而非文字区分。尺寸随缩放走。
fn draw_kind_icon(painter: &egui::Painter, at: Pos2, size: f32, kind: Kind, color: Color32) {
    let u = size / 11.0; // 以 11px 为设计基准
    let w = size;
    let r = Rect::from_min_size(at, vec2(w, w));
    let sw = (1.0 * u).max(0.4);

    match kind {
        Kind::Folder => {
            let body = Rect::from_min_size(pos2(r.min.x, r.min.y + 3.0 * u), vec2(w, 7.5 * u));
            painter.rect_filled(body, 2.0 * u, color);
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(r.min.x + 0.5 * u, r.min.y + 1.0 * u),
                    vec2(5.0 * u, 3.0 * u),
                ),
                1.2 * u,
                color,
            );
        }
        _ => {
            let body =
                Rect::from_min_size(pos2(r.min.x, r.min.y + 0.5 * u), vec2(10.5 * u, 9.5 * u));
            painter.rect_stroke(body, 2.0 * u, Stroke::new(sw, color), StrokeKind::Inside);
            let c = body.center();
            match kind {
                Kind::Image => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            pos2(c.x - 3.4 * u, c.y + 2.6 * u),
                            pos2(c.x - 0.6 * u, c.y - 1.6 * u),
                            pos2(c.x + 1.6 * u, c.y + 2.6 * u),
                        ],
                        color,
                        Stroke::NONE,
                    ));
                }
                Kind::Media => {
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            pos2(c.x - 2.0 * u, c.y - 2.8 * u),
                            pos2(c.x - 2.0 * u, c.y + 2.8 * u),
                            pos2(c.x + 3.0 * u, c.y),
                        ],
                        color,
                        Stroke::NONE,
                    ));
                }
                Kind::Code => {
                    let w2 = (1.2 * u).max(0.5);
                    painter.line_segment(
                        [pos2(c.x - 3.4 * u, c.y - 2.2 * u), pos2(c.x - 0.6 * u, c.y)],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [pos2(c.x - 0.6 * u, c.y), pos2(c.x - 3.4 * u, c.y + 2.2 * u)],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [pos2(c.x + 3.4 * u, c.y - 2.2 * u), pos2(c.x + 0.6 * u, c.y)],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [pos2(c.x + 0.6 * u, c.y), pos2(c.x + 3.4 * u, c.y + 2.2 * u)],
                        Stroke::new(w2, color),
                    );
                }
                Kind::Sheet => {
                    let w2 = (1.0 * u).max(0.4);
                    painter.line_segment(
                        [pos2(c.x - 3.6 * u, c.y), pos2(c.x + 3.6 * u, c.y)],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [
                            pos2(c.x - 1.2 * u, c.y - 3.0 * u),
                            pos2(c.x - 1.2 * u, c.y + 3.0 * u),
                        ],
                        Stroke::new(w2, color),
                    );
                }
                Kind::Pdf | Kind::Doc => {
                    let w2 = (1.1 * u).max(0.45);
                    painter.line_segment(
                        [
                            pos2(c.x - 2.8 * u, c.y - 2.4 * u),
                            pos2(c.x + 2.4 * u, c.y - 2.4 * u),
                        ],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [
                            pos2(c.x - 2.8 * u, c.y + 0.2 * u),
                            pos2(c.x + 2.4 * u, c.y + 0.2 * u),
                        ],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [
                            pos2(c.x - 2.8 * u, c.y + 2.8 * u),
                            pos2(c.x + 0.4 * u, c.y + 2.8 * u),
                        ],
                        Stroke::new(w2, color),
                    );
                }
                Kind::Text => {
                    let w2 = (1.1 * u).max(0.45);
                    painter.line_segment(
                        [
                            pos2(c.x - 3.0 * u, c.y - 2.2 * u),
                            pos2(c.x + 3.0 * u, c.y - 2.2 * u),
                        ],
                        Stroke::new(w2, color),
                    );
                    painter.line_segment(
                        [
                            pos2(c.x - 3.0 * u, c.y + 0.6 * u),
                            pos2(c.x + 3.0 * u, c.y + 0.6 * u),
                        ],
                        Stroke::new(w2, color),
                    );
                }
                _ => {
                    painter.rect_filled(
                        Rect::from_center_size(c, vec2(4.0 * u, 4.0 * u)),
                        1.0 * u,
                        color,
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------- 状态

struct CtxMenu {
    pos: Pos2,
    target: Option<PathBuf>,
    is_dir: bool,
    has_note: bool,
    title: String,
}

#[derive(Default)]
struct PreviewState {
    open: bool,
    path: Option<PathBuf>,
    loading: bool,
    data: Option<preview::Data>,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
    rx: Option<Receiver<Result<preview::Data, String>>>,
}

struct App {
    root: PathBuf,
    path_input: String,
    opts: ScanOpts,
    scanner: Scanner,
    tree: Option<tree::Node>,
    error: Option<String>,
    collapsed: HashSet<PathBuf>,
    selected: Option<PathBuf>,
    graph: Graph,

    zoom: f32,
    pan: Vec2,
    request_fit: bool,
    hover: Option<usize>,
    last_canvas: Option<Rect>,
    preview: PreviewState,

    theme: ThemeSel,
    watcher: Option<DirWatcher>,
    watch_on: bool,
    webview: Option<wry::WebView>,
    ipc_rx: Option<Receiver<String>>,
    notes: Notes,
    editing: Option<PathBuf>,
    menu_node: Option<usize>,
    menu: Option<CtxMenu>,
    last_wv_size: Option<[f32; 2]>,
    pending_note: Option<PathBuf>,
}

impl App {
    fn new(root: PathBuf) -> Self {
        let opts = ScanOpts::default();
        let mut app = Self {
            path_input: root.display().to_string(),
            root,
            opts,
            scanner: Scanner::new(opts),
            tree: None,
            error: None,
            collapsed: HashSet::new(),
            selected: None,
            graph: Graph::default(),
            zoom: 1.0,
            pan: Vec2::ZERO,
            request_fit: true,
            hover: None,
            last_canvas: None,
            preview: PreviewState::default(),
            theme: ThemeSel::System,
            watcher: None,
            watch_on: true,
            webview: None,
            ipc_rx: None,
            notes: Notes::load(),
            editing: None,
            menu_node: None,
            menu: None,
            last_wv_size: None,
            pending_note: None,
        };
        app.reload();
        app.restart_watcher();
        app
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        ctx.set_theme(self.theme.pref());
    }

    fn restart_watcher(&mut self) {
        self.watcher = if self.watch_on {
            DirWatcher::new(&self.root)
        } else {
            None
        };
    }

    fn reload(&mut self) {
        self.scanner.set_opts(self.opts);
        match self.scanner.load_root(&self.root) {
            Ok(t) => {
                self.tree = Some(t);
                self.error = None;
            }
            Err(e) => {
                self.tree = None;
                self.graph = Graph::default();
                self.error = Some(e);
            }
        }
        self.rebuild();
        self.request_fit = true;
    }

    fn rebuild(&mut self) {
        if let Some(t) = &self.tree {
            self.graph = layout::build(t, &self.collapsed);
        }
    }

    fn ensure_loaded(&mut self, path: &Path) {
        if let Some(t) = &mut self.tree
            && let Some(n) = tree::find_mut(t, path)
        {
            self.scanner.expand(n, 1);
        }
    }

    /// 文件监听说这些目录变了：重扫已加载过的那几层，没展开的不动。
    fn apply_dirty(&mut self, dirs: Vec<PathBuf>) {
        if dirs.is_empty() {
            return;
        }
        let mut touched = false;
        for d in dirs {
            if let Some(t) = &mut self.tree
                && let Some(n) = tree::find_mut(t, &d)
                && n.children.is_some()
            {
                self.scanner.rescan(n);
                touched = true;
            }
        }
        if touched {
            self.rebuild();
        }
    }

    fn activate(&mut self, path: &Path, is_dir: bool, ctx: &egui::Context) {
        self.selected = Some(path.to_path_buf());

        if is_dir {
            // 记住点击点在屏幕上的位置，重建后把节点挪回原处
            let anchor = self.anchor_of(path);
            let expanded = self
                .graph
                .nodes
                .iter()
                .find(|n| n.path == path)
                .map(|n| n.expanded)
                .unwrap_or(false);
            if expanded {
                self.collapsed.insert(path.to_path_buf());
            } else {
                self.collapsed.remove(path);
                self.ensure_loaded(path);
            }
            self.rebuild();
            if let Some((before, _world)) = anchor
                && let Some(after) = self.screen_of(path)
            {
                self.pan += before - after;
            }
            // 展开后根节点被推出视野就自动适配，否则用户会失去方位感
            if let Some(c) = self.last_canvas {
                let root_off = self
                    .graph
                    .nodes
                    .first()
                    .map(|n| !c.contains(self.rect2screen(c, n.rect).center()))
                    .unwrap_or(false);
                if root_off {
                    self.request_fit = true;
                }
            }
        }

        if self.preview.open {
            self.open_preview(path.to_path_buf(), ctx);
        }
    }

    fn open_preview(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.preview.open = true;
        self.preview.path = Some(path.clone());
        self.preview.loading = true;
        self.preview.data = None;
        self.preview.texture = None;
        self.preview.error = None;
        self.preview.rx = Some(preview::spawn(path, ctx.clone()));
    }

    fn close_preview(&mut self) {
        self.preview = PreviewState::default();
    }

    fn poll_preview(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.preview.rx else { return };
        match rx.try_recv() {
            Ok(Ok(data)) => {
                if let preview::Data::Image(img) = &data {
                    self.preview.texture = Some(ctx.load_texture(
                        "preview",
                        img.clone(),
                        egui::TextureOptions::LINEAR,
                    ));
                }
                self.preview.data = Some(data);
                self.preview.loading = false;
                self.preview.rx = None;
            }
            Ok(Err(e)) => {
                self.preview.error = Some(e);
                self.preview.loading = false;
                self.preview.rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.preview.error = Some(String::from("预览线程异常退出"));
                self.preview.loading = false;
                self.preview.rx = None;
            }
        }
    }

    fn w2s(&self, canvas: Rect, p: Pos2) -> Pos2 {
        pos2(
            canvas.min.x + p.x * self.zoom + self.pan.x,
            canvas.min.y + p.y * self.zoom + self.pan.y,
        )
    }

    fn rect2screen(&self, canvas: Rect, r: Rect) -> Rect {
        Rect::from_min_max(self.w2s(canvas, r.min), self.w2s(canvas, r.max))
    }

    fn hit(&self, canvas: Rect, pointer: Pos2) -> Option<usize> {
        let world = pos2(
            (pointer.x - canvas.min.x - self.pan.x) / self.zoom,
            (pointer.y - canvas.min.y - self.pan.y) / self.zoom,
        );
        self.graph.nodes.iter().position(|n| n.rect.contains(world))
    }

    fn fit(&mut self, canvas: Rect) {
        let b = self.graph.bounds;
        let pad = 56.0;
        let sx = (canvas.width() - pad * 2.0) / b.width().max(1.0);
        let sy = (canvas.height() - pad * 2.0) / b.height().max(1.0);
        self.zoom = sx.min(sy).clamp(0.12, 2.0);
        self.pan = (canvas.center() - canvas.min) - b.center().to_vec2() * self.zoom;
    }

    fn change_root(&mut self, p: PathBuf) {
        self.root = p;
        self.path_input = self.root.display().to_string();
        self.collapsed.clear();
        self.selected = None;
        self.close_preview();
        self.reload();
        self.restart_watcher();
    }

    /// 节点当前在屏幕上的位置（用于展开动画/保持视野）
    fn screen_of(&self, path: &Path) -> Option<Pos2> {
        let canvas = self.last_canvas?;
        let n = self.graph.nodes.iter().find(|n| n.path == path)?;
        Some(self.w2s(canvas, n.rect.center()))
    }

    fn anchor_of(&self, path: &Path) -> Option<(Pos2, Pos2)> {
        let canvas = self.last_canvas?;
        let n = self.graph.nodes.iter().find(|n| n.path == path)?;
        Some((self.w2s(canvas, n.rect.center()), n.rect.center()))
    }

    fn poll_ipc(&mut self) {
        let Some(rx) = &self.ipc_rx else { return };
        let mut msgs = Vec::new();
        while let Ok(m) = rx.try_recv() {
            msgs.push(m);
        }
        for msg in msgs {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&msg) else {
                continue;
            };
            match v["type"].as_str() {
                Some("save") => {
                    let p = v["path"].as_str().unwrap_or_default();
                    let t = v["text"].as_str().unwrap_or_default();
                    if !p.is_empty() {
                        self.notes.set(Path::new(p), t.to_owned());
                    }
                }
                Some("close") => {
                    if let Some(wv) = &self.webview {
                        let _ = wv.set_visible(false);
                    }
                    self.editing = None;
                }
                _ => {}
            }
        }
    }

    fn open_note(&mut self, path: PathBuf, ctx: &egui::Context, frame: &eframe::Frame) {
        let dark = ctx.theme() == egui::Theme::Dark;
        if self.webview.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            self.webview = create_editor(frame, tx, ctx.clone());
            self.ipc_rx = Some(rx);
        }
        let Some(wv) = &self.webview else {
            self.error = Some(String::from("WebView 创建失败，查看 stderr"));
            return;
        };

        let size = ctx.content_rect().size();
        fit_webview(wv, size.x, size.y);
        self.last_wv_size = Some([size.x, size.y]);
        let _ = wv.set_visible(true);

        let text = self.notes.get(&path).unwrap_or("").to_owned();
        let title = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut js = format!(
            "window.fmmTheme({dark});window.fmmOpen({},{},{},{dark});",
            jstr(&path.to_string_lossy()),
            jstr(&title),
            jstr(&text),
        );
        if std::env::var("FMM_SELFTEST").is_ok() {
            js.push_str("setTimeout(()=>window.fmmSelftest&&window.fmmSelftest(),900);");
        }
        let _ = wv.evaluate_script(&js);
        let _ = wv.focus();
        self.editing = Some(path);
    }

    /// 窗口尺寸变了就把 WebView 重新贴合内容区
    fn sync_webview(&mut self, ctx: &egui::Context) {
        if self.editing.is_none() {
            return;
        }
        let Some(wv) = &self.webview else { return };
        let size = ctx.content_rect().size();
        if self.last_wv_size != Some([size.x, size.y]) {
            fit_webview(wv, size.x, size.y);
            self.last_wv_size = Some([size.x, size.y]);
        }
    }

    fn collapse_all(&mut self) {
        let dirs: Vec<PathBuf> = self
            .graph
            .nodes
            .iter()
            .filter(|n| n.is_dir && n.depth > 0)
            .map(|n| n.path.clone())
            .collect();
        for d in dirs {
            self.collapsed.insert(d);
        }
        self.rebuild();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // eframe 会在系统主题变化时把偏好打回 System，这里每帧重申一次
        ctx.set_theme(self.theme.pref());
        if let Some(p) = self.pending_note.take() {
            self.open_note(p, &ctx, frame);
        }
        self.poll_ipc();
        self.poll_preview(&ctx);
        self.handle_keys(&ctx);

        // 文件监听
        if let Some(w) = &mut self.watcher {
            let dirty = w.poll(DEBOUNCE);
            let pending = w.pending();
            self.apply_dirty(dirty);
            if pending {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }

        // 全屏时系统按钮自动隐藏，左侧不再留白
        // 只有 macOS 把内容铺到标题栏下方、红黄绿浮在内容之上；
        // Windows / Linux 保留系统标题栏，不需要留白
        let fullscreen = ctx.input(|i| i.viewport().fullscreen).unwrap_or(false);
        let lead = if cfg!(target_os = "macos") && !fullscreen {
            78.0
        } else {
            10.0
        };

        egui::Panel::top("bar").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.style_mut().spacing.item_spacing.x = 6.0;

                // 左侧让开系统红黄绿；空白处可拖动窗口
                let (lead_rect, lead_resp) =
                    ui.allocate_exact_size(vec2(lead, 22.0), Sense::drag());
                if lead_resp.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                let _ = lead_rect;

                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .desired_width(300.0)
                        .hint_text("~/some/folder"),
                );
                let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if submitted || ui.small_button("打开").clicked() {
                    let p = PathBuf::from(expand_tilde(self.path_input.trim()));
                    if p.is_dir() {
                        self.change_root(p);
                    } else {
                        self.error = Some(format!("{} 不是目录", p.display()));
                    }
                }
                if ui.small_button("重扫").clicked() {
                    self.reload();
                }
                if ui.small_button("收起").clicked() {
                    self.collapse_all();
                }
                if ui.small_button("适配").clicked() {
                    self.request_fit = true;
                }
                ui.separator();
                if ui
                    .selectable_label(self.watch_on, "◉ 自动更新")
                    .on_hover_text("文件变动时自动重扫已展开的目录")
                    .clicked()
                {
                    self.watch_on = !self.watch_on;
                    self.restart_watcher();
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.style_mut().spacing.button_padding = vec2(8.0, 3.0);
                    let mut changed = false;
                    changed |= ui
                        .selectable_label(
                            self.theme == ThemeSel::Dark,
                            egui::RichText::new("☾").size(14.0),
                        )
                        .on_hover_text("暗色")
                        .clicked()
                        .then(|| self.theme = ThemeSel::Dark)
                        .is_some();
                    changed |= ui
                        .selectable_label(
                            self.theme == ThemeSel::Light,
                            egui::RichText::new("☀").size(14.0),
                        )
                        .on_hover_text("亮色")
                        .clicked()
                        .then(|| self.theme = ThemeSel::Light)
                        .is_some();
                    changed |= ui
                        .selectable_label(
                            self.theme == ThemeSel::System,
                            egui::RichText::new("⌂").size(14.0),
                        )
                        .on_hover_text("跟随系统")
                        .clicked()
                        .then(|| self.theme = ThemeSel::System)
                        .is_some();
                    if changed {
                        self.apply_theme(&ctx);
                    }
                    ui.separator();

                    let mut opts_changed = false;
                    opts_changed |= ui
                        .add(
                            egui::Slider::new(&mut self.opts.max_children, 4..=120).prefix("每层 "),
                        )
                        .on_hover_text("每个目录最多列多少项")
                        .changed();
                    opts_changed |= ui
                        .checkbox(&mut self.opts.show_hidden, "隐藏文件")
                        .on_hover_text("包含以 . 开头的文件")
                        .changed();
                    if opts_changed {
                        self.reload();
                    }
                });
            });

            // 顶部工具栏也能拖窗口
            let bar = ui.interact(
                ui.max_rect(),
                ui.scope_id().with("bar-drag"),
                Sense::click_and_drag(),
            );
            if bar.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            ui.add_space(6.0);
        });

        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(e) = &self.error {
                    ui.colored_label(Color32::from_rgb(240, 110, 110), e);
                    return;
                }
                let dark = ctx.theme() == egui::Theme::Dark;
                let dim = if dark {
                    Color32::from_gray(130)
                } else {
                    Color32::from_gray(110)
                };
                match self.hover.and_then(|i| self.graph.nodes.get(i)) {
                    Some(n) => {
                        ui.label(egui::RichText::new(n.path.display().to_string()).size(11.5));
                        if n.omitted > 0 {
                            ui.separator();
                            ui.label(
                                egui::RichText::new(format!("另有 {} 项省略", n.omitted))
                                    .size(11.5)
                                    .color(dim),
                            );
                        }
                    }
                    None => {
                        let total = self.tree.as_ref().map(tree::count).unwrap_or(0);
                        ui.label(
                            egui::RichText::new(format!(
                                "{} · {} 个节点 · 单击展开一层 / 双击打开 / 空格预览",
                                self.root.display(),
                                total
                            ))
                            .size(11.5)
                            .color(dim),
                        );
                    }
                }
            });
        });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let dark = ctx.theme() == egui::Theme::Dark;
                let p = palette(dark);
                let canvas = ui.available_rect_before_wrap();
                self.last_canvas = Some(canvas);
                let response = ui.allocate_rect(canvas, Sense::click_and_drag());

                if self.request_fit {
                    self.fit(canvas);
                    self.request_fit = false;
                }

                if response.dragged() {
                    self.pan += response.drag_delta();
                }
                let (scroll, zoom_delta, pointer) =
                    ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos()));
                // 滚轮 = 缩放；触控板捏合也走同一条路径；横向滚动仍用作平移
                let mut factor = zoom_delta;
                if response.hovered() && scroll.y.abs() > 0.3 {
                    factor *= (scroll.y * 0.0022).clamp(-0.4, 0.4) + 1.0;
                }
                if (factor - 1.0).abs() > 1e-4 {
                    let anchor = pointer.unwrap_or(canvas.center());
                    let before = pos2(
                        (anchor.x - canvas.min.x - self.pan.x) / self.zoom,
                        (anchor.y - canvas.min.y - self.pan.y) / self.zoom,
                    );
                    self.zoom = (self.zoom * factor).clamp(0.08, 6.0);
                    self.pan = vec2(
                        anchor.x - canvas.min.x - before.x * self.zoom,
                        anchor.y - canvas.min.y - before.y * self.zoom,
                    );
                } else if scroll.x != 0.0 && response.hovered() {
                    self.pan.x += scroll.x;
                }

                if self.editing.is_some() {
                    // 备注编辑器打开时，遮罩盖住画布，不吃交互
                    self.hover = None;
                    painter_dim(ui, canvas, egui::Theme::Dark == ctx.theme());
                    return;
                }

                self.hover = response.hover_pos().and_then(|p| self.hit(canvas, p));

                if response.secondary_clicked() {
                    self.menu_node = response
                        .interact_pointer_pos()
                        .and_then(|pp| self.hit(canvas, pp));
                    if self.menu_node.is_none() {
                        self.menu = None;
                    }
                }

                // 右键：记录位置与目标，菜单由自绘组件渲染
                if let Some(target) =
                    self.menu_node
                        .and_then(|i| self.graph.nodes.get(i))
                        .map(|n| {
                            (
                                n.label.clone(),
                                n.path.clone(),
                                n.is_dir,
                                self.notes.has(&n.path),
                            )
                        })
                    && let Some(pp) = response.interact_pointer_pos()
                {
                    self.menu = Some(CtxMenu {
                        pos: pp,
                        target: Some(target.1.clone()),
                        is_dir: target.2,
                        has_note: target.3,
                        title: target.0,
                    });
                }

                if response.double_clicked() {
                    if let Some(pp) = response.interact_pointer_pos()
                        && let Some(i) = self.hit(canvas, pp)
                    {
                        open_in_os(&self.graph.nodes[i].path.clone());
                    }
                } else if response.clicked()
                    && let Some(pp) = response.interact_pointer_pos()
                {
                    if let Some(i) = self.hit(canvas, pp) {
                        let (path, is_dir) = {
                            let n = &self.graph.nodes[i];
                            (n.path.clone(), n.is_dir)
                        };
                        self.activate(&path, is_dir, &ctx);
                    } else {
                        self.selected = None;
                    }
                }

                self.paint(ui, canvas, &p);
            });

        self.sync_webview(&ctx);

        let dark = ctx.theme() == egui::Theme::Dark;
        let p = palette(dark);
        self.zoom_bar(&ctx, &p);
        self.preview_ui(&ctx, &p);
        self.context_menu_ui(&ctx, frame, &p);
    }
}

impl App {
    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (space, esc, cmd_y) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::Escape),
                i.modifiers.command && i.key_pressed(egui::Key::Y),
            )
        });
        let cmd_e = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::E));
        if cmd_e {
            if let Some(p) = self.selected.clone() {
                self.pending_note = Some(p);
            }
            return;
        }
        if cmd_y {
            if let Some(path) = self.preview.path.clone().or_else(|| self.selected.clone()) {
                open_quicklook(&path);
            }
            return;
        }
        if space || esc {
            // 工具栏按钮拿到焦点后会吃掉空格（egui 的键盘激活），先夺回来
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
        }
        if esc {
            self.close_preview();
        } else if space {
            if self.preview.open {
                self.close_preview();
            } else if let Some(p) = self.selected.clone() {
                self.open_preview(p, ctx);
            }
        }
    }

    fn zoom_bar(&mut self, ctx: &egui::Context, p: &Palette) {
        egui::Area::new(egui::Id::unique("zoomctl"))
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(p.node_fill)
                    .stroke(Stroke::new(1.0, p.stroke))
                    .corner_radius(9.0)
                    .inner_margin(egui::Margin::symmetric(7, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.style_mut().spacing.item_spacing.x = 4.0;
                            if ui.small_button("−").clicked() {
                                self.zoom = (self.zoom / 1.2).clamp(0.08, 6.0);
                            }
                            ui.label(
                                egui::RichText::new(format!("{:.0}%", self.zoom * 100.0))
                                    .size(10.5)
                                    .color(p.meta),
                            );
                            if ui.small_button("+").clicked() {
                                self.zoom = (self.zoom * 1.2).clamp(0.08, 6.0);
                            }
                            if ui.small_button("适配").clicked() {
                                self.request_fit = true;
                            }
                        });
                    });
            });
    }

    fn preview_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.preview.open {
            return;
        }
        let mut close = false;
        let top = 70.0;
        let max_h = (ctx.content_rect().height() - top - 26.0).max(150.0);
        let text_max = (max_h - 92.0).max(80.0);

        egui::Window::new("preview")
            .id(egui::Id::unique("preview_win"))
            .title_bar(false)
            .resizable(true)
            .anchor(Align2::RIGHT_TOP, vec2(-16.0, top))
            .default_width(384.0)
            .min_width(220.0)
            .min_height(120.0)
            .max_height(max_h)
            .frame(
                egui::Frame::NONE
                    .fill(p.node_fill)
                    .stroke(Stroke::new(1.0, p.stroke))
                    .corner_radius(11.0)
                    .inner_margin(egui::Margin::same(11)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let title = self
                        .preview
                        .path
                        .as_ref()
                        .and_then(|x| x.file_name())
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ui.label(egui::RichText::new(title).strong().size(12.0).color(p.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("✕").clicked() {
                            close = true;
                        }
                        ui.label(egui::RichText::new("空格关闭").size(9.5).color(p.meta));
                        if let Some(x) = &self.preview.path
                            && ui
                                .small_button("⤢")
                                .on_hover_text("用系统预览打开（⌘Y）")
                                .clicked()
                        {
                            open_quicklook(x);
                        }
                    });
                });
                ui.add_space(5.0);

                if self.preview.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(egui::RichText::new("加载中…").size(11.0).color(p.meta));
                    });
                } else if let Some(e) = &self.preview.error {
                    ui.colored_label(Color32::from_rgb(236, 120, 120), e);
                }

                match &self.preview.data {
                    Some(preview::Data::Image(_)) => {
                        if let Some(tex) = &self.preview.texture {
                            let size = tex.resolution_vec2();
                            let avail_w = ui.available_width().max(120.0);
                            let avail_h = (max_h - 92.0).max(120.0);
                            let scale = (avail_w / size.x).min(avail_h / size.y).min(1.8);
                            ui.add(egui::Image::new(egui::load::SizedTexture::new(
                                tex.id(),
                                size * scale,
                            )));
                        }
                    }
                    Some(preview::Data::Text(t)) => {
                        egui::ScrollArea::vertical()
                            .max_height(text_max)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(t).monospace().size(10.5).color(p.text),
                                    )
                                    .wrap(),
                                );
                            });
                    }
                    Some(preview::Data::Info(t)) => {
                        egui::ScrollArea::vertical()
                            .max_height(text_max)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(t).size(11.5).color(p.text));
                            });
                    }
                    None => {}
                }
            });

        if close {
            self.close_preview();
        }
    }

    fn paint(&self, ui: &egui::Ui, canvas: Rect, pal: &Palette) {
        let painter = ui.painter_at(canvas);
        painter.rect_filled(canvas, 0.0, pal.canvas);

        // 所有绘制尺寸都乘 zoom，否则框缩了字不缩，必然错位
        let z = self.zoom;
        let nodes = &self.graph.nodes;
        let name_font = FontId::proportional(FONT_SIZE * z);
        let meta_font = FontId::proportional(META_SIZE * z);
        let badge_font = FontId::proportional(BADGE_SIZE * z);
        let show_text = z > 0.5;
        let show_icon = z > 0.45;
        let px = |v: f32| v * z;

        // 点阵底纹：提示画布可拖动
        let step = 26.0 * z;
        if step >= 11.0 {
            let mut dots = Vec::new();
            let mut y = canvas.min.y + (self.pan.y % step);
            while y < canvas.max.y {
                let mut x = canvas.min.x + (self.pan.x % step);
                while x < canvas.max.x {
                    dots.push(egui::Shape::circle_filled(pos2(x, y), 1.0, pal.dot));
                    x += step;
                }
                y += step;
            }
            painter.extend(dots);
        }

        // 1. 分组容器
        for n in nodes {
            let Some(g) = n.group else { continue };
            let r = self.rect2screen(canvas, g);
            if !canvas.intersects(r) {
                continue;
            }
            let c = branch_color(n.branch);
            painter.rect_filled(r, px(GROUP_CORNER), mix(pal.canvas, c, pal.group_a));
            painter.rect_stroke(
                r,
                px(GROUP_CORNER),
                Stroke::new((1.0 * z).max(0.5), mix(pal.canvas, c, pal.group_a * 2.6)),
                StrokeKind::Inside,
            );
        }

        // 2. 连线
        if z > 0.16 {
            for n in nodes {
                let Some(pi) = n.parent else { continue };
                let p = &nodes[pi];
                let a = self.w2s(canvas, pos2(p.rect.max.x, p.rect.center().y));
                let b = self.w2s(canvas, pos2(n.rect.min.x, n.rect.center().y));
                let control = ((b.x - a.x) * 0.5).max(14.0 * z);
                let color = mix(pal.canvas, branch_color(n.branch), 0.55);
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [a, pos2(a.x + control, a.y), pos2(b.x - control, b.y), b],
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new((1.4 * z).max(0.6), color),
                ));
            }
        }

        // 3. 卡片
        for (i, n) in nodes.iter().enumerate() {
            let rect = self.rect2screen(canvas, n.rect);
            if !canvas.intersects(rect) {
                continue;
            }

            let branch = branch_color(n.branch);
            let selected = self.selected.as_deref() == Some(n.path.as_path());
            let hovered = self.hover == Some(i);

            let fill = if n.depth == 0 {
                branch
            } else if n.is_dir {
                mix(
                    pal.node_fill,
                    branch,
                    pal.folder_a + if hovered { 0.06 } else { 0.0 },
                )
            } else if hovered {
                mix(pal.node_fill, Color32::from_rgb(96, 110, 140), 0.06)
            } else {
                pal.node_fill
            };

            painter.rect_filled(rect, px(CORNER), fill);
            let stroke_color = if selected {
                pal.selection
            } else if n.depth == 0 {
                mix(branch, Color32::WHITE, 0.35)
            } else if n.is_dir {
                mix(pal.canvas, branch, 0.45)
            } else {
                pal.stroke
            };
            painter.rect_stroke(
                rect,
                px(CORNER),
                Stroke::new(
                    (if selected { 1.4 } else { 1.0 } * z).max(0.5),
                    stroke_color,
                ),
                StrokeKind::Inside,
            );

            // 有备注：右上角一个小圆点
            if self.notes.has(&n.path) {
                let c = if pal.dot.a() > 20 {
                    Color32::from_rgb(240, 186, 90)
                } else {
                    Color32::from_rgb(214, 152, 42)
                };
                painter.circle_filled(
                    pos2(rect.max.x - px(4.0), rect.min.y + px(4.0)),
                    px(2.6).max(1.2),
                    c,
                );
            }

            // 左侧类型色条（仅层级 > 0 的目录）
            if n.depth > 0 && n.is_dir && z > 0.3 {
                painter.rect_filled(
                    Rect::from_min_size(
                        pos2(rect.min.x + px(3.5), rect.min.y + px(4.5)),
                        vec2(px(2.5).max(1.0), rect.height() - px(9.0)),
                    ),
                    px(1.2),
                    branch,
                );
            }

            // 图标
            if show_icon {
                let icon_color = if n.depth == 0 {
                    mix(branch, Color32::WHITE, 0.75)
                } else if n.is_dir {
                    branch
                } else {
                    kind_color(n.kind)
                };
                draw_kind_icon(
                    &painter,
                    pos2(
                        rect.min.x + px(PAD_L + 2.0),
                        rect.center().y - px(ICON_W) * 0.5,
                    ),
                    px(ICON_W),
                    n.kind,
                    icon_color,
                );
            }

            if !show_text {
                continue;
            }

            let text_color = if n.depth == 0 {
                pal.root_text
            } else {
                pal.text
            };
            painter.text(
                pos2(rect.min.x + px(PAD_L + ICON_W + ICON_GAP), rect.center().y),
                Align2::LEFT_CENTER,
                &n.label,
                name_font.clone(),
                text_color,
            );

            // 右侧：目录用角标，文件用元信息
            if let Some(badge) = &n.badge {
                if badge == "›" {
                    painter.text(
                        pos2(rect.max.x - px(PAD_R + 3.0), rect.center().y),
                        Align2::RIGHT_CENTER,
                        "›",
                        FontId::proportional(14.0 * z),
                        branch,
                    );
                    continue;
                }
                let galley =
                    painter.layout_no_wrap(badge.clone(), badge_font.clone(), pal.badge_text);
                let w = (galley.size().x + px(9.0)).max(px(18.0));
                let h = (px(BADGE_H)).min(rect.height() - px(4.0)).max(px(9.0));
                let br = Rect::from_min_size(
                    pos2(rect.max.x - w - px(5.0), rect.center().y - h * 0.5),
                    vec2(w, h),
                );
                painter.rect_filled(br, h * 0.5, pal.badge_fill);
                painter.galley(
                    pos2(
                        br.center().x - galley.size().x * 0.5,
                        br.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    pal.badge_text,
                );
            } else if !n.meta.is_empty() {
                painter.text(
                    pos2(rect.max.x - px(PAD_R), rect.center().y),
                    Align2::RIGHT_CENTER,
                    &n.meta,
                    meta_font.clone(),
                    pal.meta,
                );
            }
        }
    }
}

/// 备注编辑器打开时的画布遮罩
fn painter_dim(ui: &egui::Ui, canvas: Rect, dark: bool) {
    let a = if dark { 150 } else { 110 };
    ui.painter_at(canvas)
        .rect_filled(canvas, 0.0, Color32::from_rgba_unmultiplied(10, 12, 18, a));
}

impl App {
    fn context_menu_ui(&mut self, ctx: &egui::Context, frame: &eframe::Frame, pal: &Palette) {
        let Some(menu) = &self.menu else { return };
        let pos = menu.pos;
        let title = menu.title.clone();
        let is_dir = menu.is_dir;
        let has_note = menu.has_note;
        let target = menu.target.clone();

        let mut action: Option<&'static str> = None;
        let screen = ctx.content_rect();
        let width = 186.0;
        let origin = pos2(
            pos.x
                .min(screen.max.x - width - 10.0)
                .max(screen.min.x + 8.0),
            pos.y.min(screen.max.y - 190.0).max(screen.min.y + 8.0),
        );

        let resp = egui::Area::new(egui::Id::unique("ctxmenu"))
            .order(egui::Order::Foreground)
            .fixed_pos(origin)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.node_fill)
                    .stroke(Stroke::new(1.0, pal.stroke))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::symmetric(5, 5))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 22,
                        spread: 0,
                        color: Color32::from_black_alpha(if pal.dot.a() > 20 { 90 } else { 30 }),
                    })
                    .show(ui, |ui| {
                        ui.set_width(width - 10.0);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        // 标题行
                        ui.horizontal(|ui| {
                            ui.add_space(7.0);
                            ui.label(
                                egui::RichText::new(truncate(&title, 18))
                                    .size(11.0)
                                    .color(pal.meta),
                            );
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(2.0);

                        if menu_item(
                            ui,
                            pal,
                            if has_note {
                                "编辑备注…"
                            } else {
                                "添加备注…"
                            },
                            "⌘E",
                        ) {
                            action = Some("note");
                        }
                        if has_note && menu_item(ui, pal, "清除备注", "") {
                            action = Some("clear");
                        }
                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);
                        if !is_dir && menu_item(ui, pal, "用默认程序打开", "") {
                            action = Some("open");
                        }
                        if menu_item(ui, pal, "在访达中显示", "") {
                            action = Some("reveal");
                        }
                    });
            });
        let area_rect = resp.response.rect;

        // 点别处或按 Esc 关闭
        let clicked_out = ctx.input(|i| i.pointer.any_click())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .map(|p| !area_rect.contains(p))
                .unwrap_or(false);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        match action {
            Some("note") => {
                if let Some(t) = target.clone() {
                    self.open_note(t, ctx, frame);
                }
                self.menu = None;
            }
            Some("clear") => {
                if let Some(t) = &target {
                    self.notes.set(t, String::new());
                }
                self.menu = None;
            }
            Some("open") => {
                if let Some(t) = &target {
                    open_in_os(t);
                }
                self.menu = None;
            }
            Some("reveal") => {
                if let Some(t) = &target {
                    let p = if is_dir {
                        t.clone()
                    } else {
                        t.parent()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| t.clone())
                    };
                    open_in_os(&p);
                }
                self.menu = None;
            }
            _ => {
                if clicked_out || esc {
                    self.menu = None;
                }
            }
        }
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// 自绘菜单项：跟随主题的圆角高亮，不用 egui 默认按钮样式
fn menu_item(ui: &mut egui::Ui, pal: &Palette, label: &str, hint: &str) -> bool {
    let h = 24.0;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hot = resp.hovered();
    if hot {
        ui.painter()
            .rect_filled(rect, 6.0, pal.badge_fill.gamma_multiply(1.15));
    }
    ui.painter().text(
        pos2(rect.min.x + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        if hot {
            pal.text
        } else {
            pal.text.gamma_multiply(0.9)
        },
    );
    if !hint.is_empty() {
        ui.painter().text(
            pos2(rect.max.x - 9.0, rect.center().y),
            Align2::RIGHT_CENTER,
            hint,
            FontId::proportional(10.0),
            pal.meta,
        );
    }
    resp.clicked()
}

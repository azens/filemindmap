#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! FileMindMap — 把文件夹展开成思维导图。
//!
//! 逐层展开：默认只展开根这一层，点一下展开一层，展开结果缓存；
//! 磁盘有变化时由文件监听自动重扫对应目录。

mod editor;
mod file_io;
mod file_search;
mod fonts;
mod hand_drawn;
mod layout;
mod navigation;
mod notes;
mod preview;
mod quick_open;
mod reassociation;
mod relocation;
mod session;
mod session_lifecycle;
#[cfg(test)]
mod session_ui_tests;
mod settings;
mod tree;
mod watcher;
mod workbench;
mod workbench_style;
mod workspace;

#[cfg(test)]
mod editor_ui_tests;
#[cfg(test)]
mod navigation_ui_tests;
#[cfg(test)]
mod quick_open_ui_tests;
#[cfg(test)]
mod ui_test_support;
#[cfg(test)]
mod workspace_ui_tests;

#[cfg(test)]
mod workbench_ui_tests;

#[cfg(test)]
mod p0_navigation_ui_tests;
#[cfg(test)]
mod p0_ui_tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use eframe::egui;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use layout::{
    BADGE_H, BADGE_SIZE, CORNER, FONT_SIZE, GROUP_CORNER, Graph, ICON_GAP, ICON_W, META_SIZE,
    PAD_L, PAD_R, branch_color,
};
use notes::Notes;
use settings::ThemeSel;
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
            fonts::install(&cc.egui_ctx);
            let root_override = (!args.is_empty()).then(|| root.clone());
            let mut app = match session::default_path() {
                Ok(path) => App::with_session(
                    root_override,
                    root,
                    session::SessionStore::new(path),
                    &cc.egui_ctx,
                ),
                Err(error) => {
                    let mut app = App::new(root);
                    app.error = Some(format!("工作区配置不可用：{error}"));
                    app
                }
            };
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
            if let Ok(path) = std::env::var("FMM_OPEN_FILE") {
                app.pending_file = Some(PathBuf::from(expand_tilde(&path)));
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
    primary_fill: Color32,
    primary_hover: Color32,
}

fn palette(dark: bool, style: settings::StyleSel) -> Palette {
    if style == settings::StyleSel::HandDrawn {
        return if dark {
            Palette {
                canvas: Color32::from_rgb(23, 26, 31),
                dot: Color32::from_rgb(48, 54, 63),
                node_fill: Color32::from_rgb(30, 35, 42),
                text: Color32::from_rgb(235, 238, 242),
                meta: Color32::from_rgb(177, 185, 196),
                stroke: Color32::from_rgb(92, 105, 119),
                badge_fill: Color32::from_rgb(48, 53, 66),
                badge_text: Color32::from_rgb(210, 215, 226),
                selection: Color32::from_rgb(190, 205, 220),
                root_text: Color32::from_rgb(24, 31, 41),
                primary_fill: Color32::from_rgb(145, 164, 181),
                primary_hover: Color32::from_rgb(166, 183, 197),
            }
        } else {
            Palette {
                canvas: Color32::from_rgb(248, 249, 247),
                dot: Color32::from_rgb(215, 221, 219),
                node_fill: Color32::from_rgb(253, 254, 252),
                text: Color32::from_rgb(43, 50, 60),
                meta: Color32::from_rgb(92, 100, 112),
                stroke: Color32::from_rgb(172, 182, 192),
                badge_fill: Color32::from_rgb(231, 231, 239),
                badge_text: Color32::from_rgb(79, 83, 102),
                selection: Color32::from_rgb(69, 89, 109),
                root_text: Color32::from_rgb(43, 50, 60),
                primary_fill: Color32::from_rgb(190, 205, 215),
                primary_hover: Color32::from_rgb(174, 194, 207),
            }
        };
    }
    if dark {
        Palette {
            canvas: Color32::from_gray(10),
            dot: Color32::from_gray(38),
            node_fill: Color32::from_gray(23),
            text: Color32::from_gray(250),
            meta: Color32::from_gray(163),
            stroke: Color32::from_gray(48),
            badge_fill: Color32::from_gray(38),
            badge_text: Color32::from_gray(212),
            selection: Color32::from_gray(229),
            root_text: Color32::from_gray(23),
            primary_fill: Color32::from_gray(229),
            primary_hover: Color32::from_gray(212),
        }
    } else {
        Palette {
            canvas: Color32::WHITE,
            dot: Color32::from_gray(229),
            node_fill: Color32::WHITE,
            text: Color32::from_gray(23),
            meta: Color32::from_gray(100),
            stroke: Color32::from_gray(229),
            badge_fill: Color32::from_gray(245),
            badge_text: Color32::from_gray(82),
            selection: Color32::from_gray(23),
            root_text: Color32::from_gray(250),
            primary_fill: Color32::from_gray(23),
            primary_hover: Color32::from_gray(38),
        }
    }
}

/// Muted branch surfaces; indices keep their family when appearance changes.
fn pastel_branch(dark: bool, branch: usize) -> Color32 {
    const LIGHT: [[u8; 3]; 6] = [
        [218, 230, 235], // mist blue
        [224, 232, 218], // sage
        [237, 223, 225], // dusty rose
        [229, 223, 238], // lavender
        [239, 230, 216], // sand
        [219, 233, 230], // sea glass
    ];
    const DARK: [[u8; 3]; 6] = [
        [42, 55, 64],
        [49, 59, 48],
        [65, 49, 55],
        [55, 49, 68],
        [65, 57, 45],
        [41, 60, 58],
    ];
    let colors = if dark { &DARK } else { &LIGHT };
    let [r, g, b] = colors[branch % LIGHT.len()];
    Color32::from_rgb(r, g, b)
}

fn theme_clear_color(visuals: &egui::Visuals) -> [f32; 4] {
    visuals.panel_fill.to_normalized_gamma_f32()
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
    navigation: navigation::Navigation,
    reassociation: reassociation::Dialog,
    path_input: String,
    settings_open: bool,
    directory_open: bool,
    details_open: bool,
    modal_return_focus: Option<egui::Id>,
    restore_focus_next_frame: bool,
    editor_preferences: settings::EditorPreferences,
    node_count: usize,
    scan_reload_pending: bool,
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
    pending_map_target: Option<PathBuf>,
    frames: u32,
    hover: Option<usize>,
    last_canvas: Option<Rect>,
    map_size: Option<Vec2>,
    toolbar_height: f32,
    preview: PreviewState,

    theme: ThemeSel,
    style: settings::StyleSel,
    watcher: Option<DirWatcher>,
    watch_on: bool,
    editors: editor::Editors,
    quick_open: quick_open::QuickOpen,
    workspace: Option<workspace::Workspace>,
    pending_main_pane: Option<workspace::MainPane>,
    closing_window: bool,
    session: Option<session_lifecycle::SessionPersistence>,
    notes: Notes,
    menu: Option<CtxMenu>,
    // Note opens are applied before the docking tree is borrowed for rendering.
    pending_note: Option<PathBuf>,
    pending_file: Option<PathBuf>,
}

impl App {
    fn with_session(
        root_override: Option<PathBuf>,
        fallback_root: PathBuf,
        mut store: session::SessionStore,
        ctx: &egui::Context,
    ) -> Self {
        let (saved, error) = match store.load() {
            Ok(saved) => (saved, None),
            Err(error) => (None, Some(error)),
        };
        let ui_scale = saved
            .as_ref()
            .map_or(ctx.zoom_factor(), |state| state.ui_scale);
        let restore_layout = root_override.is_none();
        let initially_dirty = !restore_layout || saved.is_none();
        let root = root_override
            .or_else(|| saved.as_ref().map(|state| state.root.clone()))
            .unwrap_or(fallback_root);
        let preferences = saved
            .as_ref()
            .map(|state| state.preferences)
            .unwrap_or_default();
        let mut app = Self::with_preferences(root, preferences);
        if restore_layout && let Some(saved) = saved {
            app.workspace = Some(workspace::Workspace::restore(saved.workspace));
        }
        ctx.set_zoom_factor(ui_scale);
        let state = session::SessionState {
            root: app.root.clone(),
            ui_scale,
            preferences,
            workspace: app
                .workspace
                .as_ref()
                .expect("workspace outside render")
                .snapshot(),
        };
        app.session = Some(session_lifecycle::SessionPersistence::new(
            store,
            state,
            initially_dirty,
            error,
        ));
        app
    }

    fn begin_window_close(&mut self, ctx: &egui::Context) {
        self.settings_open = false;
        self.directory_open = false;
        self.details_open = false;
        self.modal_return_focus = None;
        self.restore_focus_next_frame = false;
        self.reassociation.close();
        self.quick_open.cancel();
        self.pending_note = None;
        self.pending_file = None;
        self.menu = None;
        if self.editors.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing_window = true;
            self.editors.request_close_all();
        }
    }

    fn new(root: PathBuf) -> Self {
        Self::with_preferences(root, settings::Preferences::default())
    }

    fn with_preferences(root: PathBuf, preferences: settings::Preferences) -> Self {
        let root = std::path::absolute(&root).unwrap_or(root);
        let opts = ScanOpts {
            max_children: preferences.max_children,
            show_hidden: preferences.show_hidden,
            ..ScanOpts::default()
        };
        let mut app = Self {
            path_input: root.display().to_string(),
            navigation: navigation::Navigation::new(root.clone()),
            reassociation: reassociation::Dialog::default(),
            settings_open: false,
            directory_open: false,
            details_open: false,
            modal_return_focus: None,
            restore_focus_next_frame: false,
            editor_preferences: preferences.editor,
            node_count: 0,
            scan_reload_pending: false,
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
            pending_map_target: None,
            frames: 0,
            hover: None,
            last_canvas: None,
            map_size: None,
            toolbar_height: 0.0,
            preview: PreviewState::default(),
            theme: preferences.theme,
            style: preferences.style,
            watcher: None,
            watch_on: preferences.watch_on,
            editors: editor::Editors::new(),
            quick_open: quick_open::QuickOpen::default(),
            workspace: Some(workspace::Workspace::default()),
            pending_main_pane: None,
            closing_window: false,
            session: None,
            notes: Notes::load(),
            menu: None,
            pending_note: None,
            pending_file: None,
        };
        app.reload();
        app.restart_watcher();
        app
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        ctx.set_theme(self.theme.pref());
        workbench_style::install(ctx, self.style);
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
        self.node_count = self.tree.as_ref().map(tree::count).unwrap_or(0);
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
                self.scanner.rescan(n, self.selected.as_deref());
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

    fn apply_navigation(&mut self, plan: tree::RevealPlan, ctx: &egui::Context) {
        let result = self
            .tree
            .as_mut()
            .ok_or_else(|| String::from("当前工作区不可用"))
            .and_then(|root| self.scanner.apply_reveal(root, plan));
        let path = match result {
            Ok(path) => path,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        for ancestor in path.ancestors() {
            self.collapsed.remove(ancestor);
        }
        self.rebuild();
        self.activate(&path, false, ctx);
        self.workspace
            .as_mut()
            .expect("workspace outside render")
            .activate_main_pane(workspace::MainPane::Map);
        self.pending_main_pane = None;
        self.pending_map_target = Some(path.clone());
        self.pending_file = Some(path);
        self.error = None;
        ctx.request_repaint();
    }

    fn open_preview(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.preview.open = true;
        self.preview.path = Some(path.clone());
        self.preview.loading = true;
        self.preview.data = None;
        self.preview.texture = None;
        self.preview.error = None;
        self.preview.rx = Some(preview::spawn(path, ctx.clone()));
        if let Some(workspace) = &mut self.workspace {
            workspace.set_preview_visible(true);
        }
        self.pending_main_pane = Some(workspace::MainPane::Preview);
    }

    fn close_preview(&mut self) {
        self.preview = PreviewState::default();
        if let Some(workspace) = &mut self.workspace {
            workspace.set_preview_visible(false);
        }
        self.pending_main_pane = Some(workspace::MainPane::Map);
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
        // Fixed margins can exceed a small pane and collapse its fit to minimum zoom.
        let padding = canvas.size() * 0.1;
        let sx = (canvas.width() - padding.x.min(56.0) * 2.0) / b.width().max(1.0);
        let sy = (canvas.height() - padding.y.min(56.0) * 2.0) / b.height().max(1.0);
        self.zoom = sx.min(sy).clamp(0.12, 2.0);
        self.pan = (canvas.center() - canvas.min) - b.center().to_vec2() * self.zoom;
    }

    fn change_root(&mut self, path: PathBuf) -> bool {
        self.navigate_root(navigation::Request::Open(path))
    }

    fn navigate_root(&mut self, request: navigation::Request) -> bool {
        self.scanner.set_opts(self.opts);
        let scanner = &mut self.scanner;
        let tree = match self
            .navigation
            .navigate(request, |path| scanner.load_root(path))
        {
            Ok(Some(tree)) => tree,
            Ok(None) => return true,
            Err(error) => {
                self.error = Some(error);
                return false;
            }
        };
        self.quick_open.cancel();
        self.root = self.navigation.current().to_owned();
        self.path_input = self.root.display().to_string();
        self.collapsed.clear();
        self.selected = None;
        self.pending_map_target = None;
        self.close_preview();
        self.tree = Some(tree);
        self.error = None;
        self.rebuild();
        self.request_fit = true;
        self.restart_watcher();
        true
    }

    fn reassociate_paths(&mut self, old: &Path, new: &Path) -> Result<bool, String> {
        let prepared_root = match relocation::rebased_path(&self.root, old, new) {
            Some(path) => Some(
                self.scanner
                    .load_root(&path)
                    .map_err(|error| format!("重新关联失败：工作区目录不可用：{error}"))?,
            ),
            None => None,
        };
        relocation::reassociate(
            old,
            new,
            &mut self.notes,
            &mut self.editors,
            self.workspace.as_mut().expect("workspace outside render"),
        )
        .map_err(|error| format!("重新关联失败：{error}"))?;
        let rebase = |path: &Path| {
            relocation::rebased_path(path, old, new).unwrap_or_else(|| path.to_owned())
        };
        self.navigation.rebase(old, new);
        if self.root != self.navigation.current() {
            self.root = self.navigation.current().to_owned();
            self.path_input = self.root.display().to_string();
        }
        self.selected = self.selected.as_deref().map(rebase);
        self.collapsed = self.collapsed.iter().map(|path| rebase(path)).collect();
        self.pending_file = self.pending_file.as_deref().map(rebase);
        self.pending_note = self.pending_note.as_deref().map(rebase);
        self.pending_map_target = self.pending_map_target.as_deref().map(rebase);
        if self
            .preview
            .path
            .as_deref()
            .is_some_and(|path| path.starts_with(old))
        {
            self.close_preview();
        }
        self.quick_open.cancel();
        self.menu = None;
        let root_moved = prepared_root.is_some();
        if let Some(tree) = prepared_root {
            self.tree = Some(tree);
            self.rebuild();
            self.request_fit = true;
        }
        Ok(root_moved)
    }

    fn poll_filesystem(&mut self, ctx: &egui::Context) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        watcher.attach_context(ctx);
        let changes = watcher.poll_changes(DEBOUNCE);
        let pending = watcher.pending();
        let mut root_moved = false;
        let mut error = None;
        for rename in changes.renames {
            match self.reassociate_paths(&rename.old, &rename.new) {
                Ok(moved) => root_moved |= moved,
                Err(message) => {
                    error.get_or_insert(message);
                }
            }
        }
        if root_moved {
            self.restart_watcher();
        } else {
            self.apply_dirty(changes.dirty_dirs);
        }
        if changes.uncertain_rename && error.is_none() {
            error = Some("外部移动无法确认，原备注已保留；可在更多中重新关联".to_owned());
        }
        if let Some(error) = error {
            self.error = Some(error);
        }
        if pending {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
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
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme_clear_color(visuals)
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        workbench_style::install(&ctx, self.style);
        let modal_at_start = self.modal_open();
        let popup_at_start = egui::Popup::is_any_open(&ctx);
        // Remember focus before pointer-down moves it onto a command button.
        // Popup/modal interactions must not replace the editor to return to.
        if !modal_at_start && !popup_at_start && ctx.input(|input| input.pointer.any_pressed()) {
            self.modal_return_focus = ctx.memory(|memory| memory.focused());
        }
        let previous_focus = self
            .modal_return_focus
            .or_else(|| ctx.memory(|memory| memory.focused()));
        let restore_modal_focus = modal_at_start
            && !popup_at_start
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if restore_modal_focus && self.reassociation.is_open() {
            self.restore_focus_next_frame = true;
        }
        if restore_modal_focus {
            self.settings_open = false;
            self.directory_open = false;
            self.details_open = false;
            self.reassociation.close();
            ctx.request_repaint();
        }
        let preferences = self.preferences();
        if let Some(session) = &mut self.session {
            session.observe_preferences(preferences);
        }
        // eframe 会在系统主题变化时把偏好打回 System，这里每帧重申一次
        ctx.set_theme(self.theme.pref());
        // 终端启动的二进制默认不是活跃应用，前几帧主动请求一次焦点
        self.frames += 1;
        if self.frames <= 3 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        // Apply confirmed moves before note autosave can write the former path.
        self.poll_filesystem(&ctx);
        for id in self.editors.poll(&mut self.notes, &ctx) {
            self.workspace
                .as_mut()
                .expect("workspace outside render")
                .close_editor(id);
        }
        if let Some(error) = self.editors.take_error() {
            self.error = Some(error);
            self.closing_window = false;
        }
        let close_cancelled = self.editors.take_close_cancelled();
        if close_cancelled {
            self.closing_window = false;
            if let Some(session) = &mut self.session {
                session.cancel_close();
            }
        }
        let mut close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested {
            egui::Popup::close_all(&ctx);
            self.menu = None;
            self.settings_open = false;
            self.directory_open = false;
            self.details_open = false;
            self.reassociation.close();
            self.quick_open.cancel();
            if !self.closing_window
                && let Some(session) = &mut self.session
                && !session.prepare_close(
                    &self.root,
                    self.workspace.as_ref().expect("workspace outside render"),
                    ctx.zoom_factor(),
                )
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                close_requested = false;
            }
        }
        if close_requested {
            self.begin_window_close(&ctx);
        }
        if self.closing_window && self.editors.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.poll_preview(&ctx);
        if !self.closing_window && !self.modal_open() && !modal_at_start && !popup_at_start {
            self.handle_keys(&ctx);
        }
        if !self.modal_open()
            && let Some(plan) = self.quick_open.ui(&ctx)
        {
            self.apply_navigation(plan, &ctx);
        }
        if let Some(path) = self.pending_note.take() {
            self.editors
                .focus_document(&path, editor::DocumentKind::Note);
            self.workspace
                .as_mut()
                .expect("workspace outside render")
                .open(path, editor::DocumentKind::Note);
        }
        if let Some(path) = self.pending_file.take() {
            self.editors
                .focus_document(&path, editor::DocumentKind::File);
            self.workspace
                .as_mut()
                .expect("workspace outside render")
                .open(path, editor::DocumentKind::File);
        }

        // 全屏时系统按钮自动隐藏，左侧不再留白
        // 只有 macOS 把内容铺到标题栏下方、红黄绿浮在内容之上；
        // Windows / Linux 保留系统标题栏，不需要留白
        let fullscreen = ctx.input(|i| i.viewport().fullscreen).unwrap_or(false);
        let lead = if cfg!(target_os = "macos") && !fullscreen {
            78.0 / ctx.zoom_factor()
        } else {
            10.0
        };

        let toolbar_height = self.command_bar(ui, lead, modal_at_start, previous_focus);
        if !self.closing_window
            && let Some(session) = &mut self.session
            && session.status_ui(
                ui,
                &self.root,
                self.workspace.as_ref().expect("workspace outside render"),
                ctx.zoom_factor(),
            )
        {
            self.begin_window_close(&ctx);
        }
        // Panels clip to their previous measured height. Repaint once when wrapping
        // changes it so the newly sized toolbar is fully visible without another input.
        if (toolbar_height - self.toolbar_height).abs() > 0.5 {
            self.toolbar_height = toolbar_height;
            ctx.request_repaint();
        }

        self.status_bar(ui, modal_at_start, previous_focus);

        self.last_canvas = None;
        self.hover = None;
        let mut workspace = self.workspace.take().expect("workspace outside render");
        workspace.set_preview_visible(self.preview.open);
        if let Some(pane) = self.pending_main_pane.take()
            && (!matches!(pane, workspace::MainPane::Preview) || self.preview.open)
        {
            workspace.activate_main_pane(pane);
        }
        if let Some(id) = self.editors.pending_close() {
            workspace.activate_editor(id);
        }
        let output = egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(ctx.global_style().visuals.panel_fill))
            .show(ui, |ui| {
                if self.modal_open() || modal_at_start || popup_at_start {
                    ui.disable();
                }
                workspace.ui(ui, |ui, pane| match pane {
                    workspace::Pane::Map => self.map_ui(ui),
                    workspace::Pane::Preview => self.preview_pane_ui(ui),
                    workspace::Pane::Editor { id, path, kind } => {
                        self.editors
                            .ui(ui, *id, path, *kind, &self.notes, self.editor_preferences)
                    }
                })
            })
            .inner;
        workspace.set_preview_visible(self.preview.open);

        for id in output.close {
            if self.editors.contains(id) {
                self.editors.request_close(id);
                workspace.activate_editor(id);
                ctx.request_repaint();
            } else {
                workspace.close_editor(id);
            }
        }
        self.workspace = Some(workspace);
        self.modal_ui(&ctx);
        let recovering = self.reassociation.is_open();
        if let Some((old, new)) = self.reassociation.show(&ctx, &self.notes) {
            let workspace = self.workspace.as_ref().expect("workspace outside render");
            if !relocation::has_association(&old, &self.notes, &self.editors, workspace) {
                self.reassociation
                    .report_error("原路径没有可重新关联的备注或编辑器".to_owned());
            } else {
                match self.reassociate_paths(&old, &new) {
                    Ok(root_moved) => {
                        if !root_moved {
                            self.reload();
                        } else {
                            self.restart_watcher();
                        }
                        self.reassociation.close();
                    }
                    Err(error) => self.reassociation.report_error(error),
                }
            }
        }
        if recovering && !self.reassociation.is_open() {
            // The modal still owns this frame's focus scope. Restore only once
            // the next frame has enabled the original editor again.
            self.restore_focus_next_frame = true;
            ctx.request_repaint();
        }
        if restore_modal_focus
            && !self.restore_focus_next_frame
            && let Some(id) = self.modal_return_focus.take()
        {
            // Disabled TextEdit widgets surrender focus while rendering.
            ctx.memory_mut(|memory| memory.request_focus(id));
        }
        if self.restore_focus_next_frame
            && !modal_at_start
            && !popup_at_start
            && !self.modal_open()
            && !self.closing_window
        {
            self.restore_focus_next_frame = false;
            if let Some(id) = self.modal_return_focus.take() {
                ctx.memory_mut(|memory| memory.request_focus(id));
            }
        }
        let preferences = self.preferences();
        if !self.closing_window
            && let Some(session) = &mut self.session
        {
            session.observe_preferences(preferences);
            session.observe(
                &self.root,
                ctx.zoom_factor(),
                output.changed || close_cancelled,
            );
            session.tick(
                self.workspace.as_ref().expect("workspace outside render"),
                &ctx,
            );
        }

        let dark = ctx.theme() == egui::Theme::Dark;
        let p = palette(dark, self.style);
        if self.last_canvas.is_some() && !self.modal_open() && !modal_at_start && !popup_at_start {
            self.zoom_bar(&ctx, &p);
        }
        if !self.closing_window && !self.modal_open() && !modal_at_start {
            self.context_menu_ui(&ctx, &p);
        }
        if let Some(watcher) = &self.watcher {
            watcher.attach_context(&ctx);
        }
        if popup_at_start
            && !egui::Popup::is_any_open(&ctx)
            && !self.modal_open()
            && !self.quick_open.is_open()
            && !self.closing_window
            && let Some(id) = self.modal_return_focus.take()
        {
            ctx.memory_mut(|memory| memory.request_focus(id));
            ctx.request_repaint();
        }
    }
}

impl App {
    fn map_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let dark = ctx.theme() == egui::Theme::Dark;
        let p = palette(dark, self.style);
        let canvas = ui.available_rect_before_wrap();
        if let Some(previous) = self.map_size {
            self.pan += (canvas.size() - previous) * 0.5;
        }
        self.map_size = Some(canvas.size());
        self.last_canvas = Some(canvas);
        let response = ui.allocate_rect(canvas, Sense::click_and_drag());

        if self.request_fit {
            self.fit(canvas);
            self.request_fit = false;
        }
        if let Some(path) = self.pending_map_target.take()
            && let Some(node) = self.graph.nodes.iter().find(|node| node.path == path)
        {
            let context = node
                .path
                .parent()
                .and_then(|path| self.graph.nodes.iter().find(|parent| parent.path == path))
                .map_or(node.rect, |parent| parent.rect.union(node.rect));
            let fit = |rect: Rect| {
                ((canvas.width() - 32.0) / rect.width())
                    .min((canvas.height() - 32.0) / rect.height())
            };
            let context_fit = fit(context);
            // Preserve path context when readable; cramped panes prioritize the file.
            let (focus, limit) = if context_fit >= 0.85 {
                (context, context_fit)
            } else {
                (node.rect, fit(node.rect).max(0.85))
            };
            self.zoom = self.zoom.max(0.85).min(limit);
            self.pan = canvas.size() * 0.5 - focus.center().to_vec2() * self.zoom;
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
        if response.hovered() && (factor - 1.0).abs() > 1e-4 {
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

        self.hover = response.hover_pos().and_then(|p| self.hit(canvas, p));

        if response.secondary_clicked() {
            self.menu = response.interact_pointer_pos().and_then(|pos| {
                let node = self
                    .hit(canvas, pos)
                    .and_then(|i| self.graph.nodes.get(i))?;
                Some(CtxMenu {
                    pos,
                    target: Some(node.path.clone()),
                    is_dir: node.is_dir,
                    has_note: self.notes.has(&node.path),
                    title: node.label.clone(),
                })
            });
        }

        if response.double_clicked() {
            if let Some(pp) = response.interact_pointer_pos()
                && let Some(i) = self.hit(canvas, pp)
            {
                let node = &self.graph.nodes[i];
                if node.is_dir {
                    let path = node.path.clone();
                    self.change_root(path);
                    ctx.request_repaint();
                }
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
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.open_settings(ctx);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::P)) {
            if !self.closing_window && !self.quick_open.is_open() {
                self.quick_open.open(ctx, &self.root, self.opts);
            }
            return;
        }
        if self.quick_open.is_open() {
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            if let Some(path) = self.selected.as_ref().filter(|path| path.is_file()) {
                self.pending_file = Some(path.clone());
            }
            return;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft)) {
            self.navigate_root(navigation::Request::Back);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight)) {
            self.navigate_root(navigation::Request::Forward);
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
            .fixed_pos(self.last_canvas.expect("visible canvas").left_bottom() + vec2(12.0, -46.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_clip_rect(self.last_canvas.expect("visible canvas"));
                egui::Frame::NONE
                    .fill(p.node_fill)
                    .stroke(Stroke::new(1.0, p.stroke))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(7, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.style_mut().spacing.item_spacing.x = 4.0;
                            if ui.small_button("-").clicked() {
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

    fn preview_pane_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = palette(ctx.theme() == egui::Theme::Dark, self.style);
        let mut close = false;
        let max_h = ui.available_height();
        let text_max = (max_h - 40.0).max(0.0);
        ui.horizontal(|ui| {
            let title = self
                .preview
                .path
                .as_ref()
                .and_then(|x| x.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            ui.label(
                egui::RichText::new(truncate(&title, 34))
                    .strong()
                    .size(12.5)
                    .color(p.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let close_button = ui
                    .small_button(egui::RichText::new("×").size(14.0))
                    .on_hover_text("关闭（空格 / Esc）· 系统预览 Ctrl/Cmd+Y");
                close_button.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "关闭预览")
                });
                if close_button.clicked() {
                    close = true;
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
            ui.colored_label(ui.visuals().error_fg_color, e);
        }

        match &self.preview.data {
            Some(preview::Data::Image(_)) => {
                if let Some(tex) = &self.preview.texture {
                    let size = tex.resolution_vec2();
                    let avail_w = ui.available_width().max(120.0);
                    let avail_h = (max_h - 40.0).max(1.0);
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

        if close {
            self.close_preview();
            ctx.request_repaint();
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
        let hand_drawn = self.style == settings::StyleSel::HandDrawn;
        let dark = ui.ctx().theme() == egui::Theme::Dark;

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
        for (i, n) in nodes.iter().enumerate() {
            let Some(g) = n.group else { continue };
            let r = self.rect2screen(canvas, g);
            if !canvas.intersects(r) {
                continue;
            }
            let group_fill = if hand_drawn {
                pastel_branch(dark, n.branch)
            } else {
                pal.badge_fill
            };
            painter.rect_filled(r, px(GROUP_CORNER), group_fill);
            let stroke = Stroke::new((1.0 * z).max(0.5), pal.stroke);
            if self.style == settings::StyleSel::HandDrawn {
                hand_drawn::outline(&painter, r, stroke, i as u64, z);
            } else {
                painter.rect_stroke(r, px(GROUP_CORNER), stroke, StrokeKind::Inside);
            }
        }

        // 2. 连线
        if z > 0.16 {
            for (i, n) in nodes.iter().enumerate() {
                let Some(pi) = n.parent else { continue };
                let p = &nodes[pi];
                let a = self.w2s(canvas, pos2(p.rect.max.x, p.rect.center().y));
                let b = self.w2s(canvas, pos2(n.rect.min.x, n.rect.center().y));
                let control = ((b.x - a.x) * 0.5).max(14.0 * z);
                let color = pal.stroke;
                let stroke = Stroke::new((1.15 * z).max(0.6), color);
                if self.style == settings::StyleSel::HandDrawn {
                    hand_drawn::connector(&painter, a, b, control, stroke, i as u64, z);
                } else {
                    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                        [a, pos2(a.x + control, a.y), pos2(b.x - control, b.y), b],
                        false,
                        Color32::TRANSPARENT,
                        stroke,
                    ));
                }
            }
        }

        // 3. 卡片
        for (i, n) in nodes.iter().enumerate() {
            let rect = self.rect2screen(canvas, n.rect);
            if !canvas.intersects(rect) {
                continue;
            }

            let branch = if hand_drawn {
                pastel_branch(dark, n.branch)
            } else {
                branch_color(n.branch)
            };
            let selected = self.selected.as_deref() == Some(n.path.as_path());
            let hovered = self.hover == Some(i);
            let root_color = pal.primary_fill;

            let fill = if n.depth == 0 {
                root_color
            } else if hand_drawn {
                branch
            } else if hovered || (n.is_dir && n.expanded) {
                pal.badge_fill
            } else {
                pal.node_fill
            };

            painter.rect_filled(rect, px(CORNER), fill);
            let stroke_color = if n.depth == 0 && (selected || (hand_drawn && hovered)) {
                pal.root_text
            } else if selected || (hand_drawn && hovered) {
                pal.selection
            } else if n.depth == 0 {
                root_color
            } else {
                pal.stroke
            };
            let stroke = Stroke::new(
                (if selected { 2.0 } else { 1.0 } * z).max(0.5),
                stroke_color,
            );
            if self.style == settings::StyleSel::HandDrawn {
                hand_drawn::outline(&painter, rect, stroke, i as u64, z);
            }
            if selected || (hand_drawn && hovered) || self.style == settings::StyleSel::Neutral {
                painter.rect_stroke(rect, px(CORNER), stroke, StrokeKind::Inside);
            }

            // 有备注：右上角一个小圆点
            if self.notes.has(&n.path) {
                let c = if pal.canvas.r() < 128 {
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
                    if z > 0.6 {
                        branch
                    } else {
                        branch.gamma_multiply(0.8)
                    },
                );
            }

            // 图标
            if show_icon {
                let icon_color = if n.depth == 0 {
                    pal.root_text
                } else if n.is_dir {
                    pal.meta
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
                        if n.depth == 0 {
                            pal.root_text
                        } else {
                            pal.meta
                        },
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

impl App {
    fn context_menu_ui(&mut self, ctx: &egui::Context, pal: &Palette) {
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
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(5, 5))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 22,
                        spread: 0,
                        color: Color32::from_black_alpha(if ctx.theme() == egui::Theme::Dark {
                            90
                        } else {
                            30
                        }),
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
                            "Ctrl/Cmd+E",
                        ) {
                            action = Some("note");
                        }
                        if has_note && menu_item(ui, pal, "清除备注", "") {
                            action = Some("clear");
                        }
                        if !is_dir && menu_item(ui, pal, "编辑文件…", "Ctrl/Cmd+O") {
                            action = Some("edit_file");
                        }
                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);
                        if !is_dir && menu_item(ui, pal, "用默认程序打开", "") {
                            action = Some("open");
                        }
                        if menu_item(ui, pal, "打开原始目录", "") {
                            action = Some("reveal");
                        }
                    });
            });
        let area_rect = resp.response.rect;

        // 点别处或按 Esc 关闭
        let clicked_out = ctx.input(|i| i.pointer.primary_clicked())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .map(|p| !area_rect.contains(p))
                .unwrap_or(false);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        match action {
            Some("note") => {
                if let Some(t) = target.clone() {
                    self.pending_note = Some(t);
                    ctx.request_repaint();
                }
                self.menu = None;
            }
            Some("clear") => {
                if let Some(t) = &target
                    && let Err(error) = self.editors.clear_note(t, &mut self.notes)
                {
                    self.error = Some(format!("清除备注失败：{error}"));
                }
                self.menu = None;
            }
            Some("edit_file") => {
                self.pending_file = target.clone();
                self.menu = None;
                ctx.request_repaint();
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
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let hot = resp.hovered();
    if hot {
        ui.painter().rect_filled(rect, 6.0, pal.badge_fill);
    }
    ui.painter().text(
        pos2(rect.min.x + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        pal.text,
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

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::file_search::{FileLookup, FileSearch, SearchSnapshot, SearchUpdate};
use crate::tree::{RevealPlan, ScanOpts};

type LookupFactory =
    dyn FnMut(PathBuf, ScanOpts, egui::Context) -> Result<Box<dyn FileLookup>, String>;

pub struct QuickOpen {
    session: Option<Session>,
    restore_focus: Option<egui::Id>,
    lookup_factory: Box<LookupFactory>,
}

struct Session {
    search: Option<Box<dyn FileLookup>>,
    query: String,
    snapshot: Option<SearchSnapshot>,
    error: Option<String>,
    opening: bool,
    prepared: Option<RevealPlan>,
    focus_query: bool,
    selected: Selection,
    context: egui::Context,
    previous_focus: Option<egui::Id>,
    composing: bool,
}

enum Selection {
    Best,
    Explicit(PathBuf),
}

impl Selection {
    fn index(&self, snapshot: &SearchSnapshot) -> Option<usize> {
        match self {
            Self::Best => (!snapshot.matches.is_empty()).then_some(0),
            Self::Explicit(path) => snapshot.matches.iter().position(|file| file.path == *path),
        }
    }
}

fn modal_id() -> egui::Id {
    egui::Id::unique("workspace_quick_open")
}

fn query_id() -> egui::Id {
    egui::Id::unique("workspace_quick_open_query")
}

impl Default for QuickOpen {
    fn default() -> Self {
        Self::with_lookup_factory(|root, opts, ctx| {
            FileSearch::start(root, opts, ctx).map(|search| Box::new(search) as Box<dyn FileLookup>)
        })
    }
}

impl QuickOpen {
    pub fn with_lookup_factory(
        factory: impl FnMut(PathBuf, ScanOpts, egui::Context) -> Result<Box<dyn FileLookup>, String>
        + 'static,
    ) -> Self {
        Self {
            session: None,
            restore_focus: None,
            lookup_factory: Box::new(factory),
        }
    }

    pub fn open(&mut self, ctx: &egui::Context, root: &Path, opts: ScanOpts) {
        self.cancel();
        self.restore_focus = None;
        let (search, error) = match (self.lookup_factory)(root.to_path_buf(), opts, ctx.clone()) {
            Ok(search) => (Some(search), None),
            Err(error) => (None, Some(error)),
        };
        self.session = Some(Session {
            search,
            query: String::new(),
            snapshot: None,
            error,
            opening: false,
            prepared: None,
            focus_query: true,
            selected: Selection::Best,
            context: ctx.clone(),
            previous_focus: ctx.memory(|memory| memory.focused()),
            composing: false,
        });
        ctx.memory_mut(|memory| {
            memory.set_modal_layer(egui::LayerId::new(egui::Order::Foreground, modal_id()));
            memory.request_focus(query_id());
        });
        ctx.request_repaint();
    }

    pub fn is_open(&self) -> bool {
        self.session.is_some()
    }

    pub fn cancel(&mut self) {
        if let Some(session) = self.session.take() {
            self.restore_focus = session.previous_focus;
            session.context.memory_mut(|memory| {
                if let Some(id) = session.previous_focus {
                    memory.request_focus(id);
                } else {
                    memory.surrender_focus(query_id());
                }
            });
            session.context.request_repaint();
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) -> Option<RevealPlan> {
        let mut block_navigation = false;
        if let Some(session) = self.session.as_mut() {
            block_navigation = session.composing;
            ctx.input(|input| {
                for event in &input.events {
                    match event {
                        egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                            session.composing = !text.is_empty();
                            block_navigation = true;
                        }
                        egui::Event::Ime(egui::ImeEvent::Commit(_)) => {
                            session.composing = false;
                            block_navigation = true;
                        }
                        #[expect(
                            deprecated,
                            reason = "Legacy integrations can still send IME shutdown events."
                        )]
                        egui::Event::Ime(egui::ImeEvent::Disabled) => {
                            session.composing = false;
                            block_navigation = true;
                        }
                        _ => {}
                    }
                }
            });
        }
        if block_navigation {
            // These keys belong to the native candidate window, not TextEdit's cursor.
            // Keeping them out of TextEdit also preserves its preedit replacement range.
            ctx.input_mut(|input| {
                for key in [
                    egui::Key::ArrowDown,
                    egui::Key::ArrowUp,
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                    egui::Key::Enter,
                    egui::Key::Escape,
                ] {
                    input.consume_key(egui::Modifiers::NONE, key);
                }
            });
        }
        // Closing before rendering also releases egui's modal layer for the next frame.
        if self.is_open()
            && !block_navigation
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.cancel();
            return None;
        }
        if let Some(id) = self.restore_focus {
            ctx.memory_mut(|memory| memory.request_focus(id));
            if ctx.memory(|memory| memory.top_modal_layer().is_none()) {
                self.restore_focus = None;
            } else {
                ctx.request_repaint();
            }
        }
        let session = self.session.as_mut()?;
        if let Some(plan) = session.prepared.take() {
            self.session = None;
            return Some(plan);
        }
        let mut opened = None;
        while let Some(update) = session.search.as_mut().and_then(|search| search.poll()) {
            match update {
                SearchUpdate::Snapshot(snapshot) => {
                    session.snapshot = Some(snapshot);
                }
                SearchUpdate::Opened(Ok(plan)) => {
                    opened = Some(plan);
                }
                SearchUpdate::Opened(Err(error)) => {
                    session.opening = false;
                    session.error = Some(error);
                }
                SearchUpdate::Failed(error) => {
                    session.opening = false;
                    session.error = Some(error);
                }
            }
        }

        let mut activate = None;
        let mut close = false;
        let modal = egui::Modal::new(modal_id()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).clamp(1.0, 560.0));
            ui.heading("快速打开文件");
            if let Some(snapshot) = &session.snapshot
                && !snapshot.matches.is_empty()
                && !session.opening
                && !block_navigation
            {
                let down = ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                });
                let up = ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                });
                if down || up {
                    let selected = session.selected.index(snapshot);
                    let index = if down {
                        selected.map_or(0, |index| (index + 1).min(snapshot.matches.len() - 1))
                    } else {
                        selected.map_or(snapshot.matches.len() - 1, |index| index.saturating_sub(1))
                    };
                    session.selected = Selection::Explicit(snapshot.matches[index].path.clone());
                }
            }
            let label = ui.label("搜索工作区文件");
            let query = ui
                .add(
                    egui::TextEdit::singleline(&mut session.query)
                        .id(query_id())
                        .return_key(None)
                        .event_filter(egui::EventFilter {
                            escape: true,
                            vertical_arrows: true,
                            ..Default::default()
                        })
                        .hint_text("搜索工作区文件")
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
            if session.focus_query {
                query.request_focus();
                session.focus_query = false;
            }
            if query.changed() {
                opened = None;
                session.snapshot = None;
                session.error = None;
                session.opening = false;
                session.selected = Selection::Best;
                if let Some(search) = session.search.as_mut()
                    && let Err(error) = search.query(&session.query)
                {
                    session.error = Some(error);
                }
            }
            let enter = !block_navigation
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if session.opening {
                ui.label("正在打开…");
            } else if let Some(snapshot) = &session.snapshot {
                let selected = session.selected.index(snapshot);
                if matches!(session.selected, Selection::Explicit(_)) && selected.is_none() {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        "所选文件已不在结果中，请重新选择",
                    );
                }
                if snapshot.complete {
                    ui.label(format!(
                        "{} 个匹配 · 已索引 {} 个文件",
                        snapshot.matched, snapshot.indexed
                    ));
                } else {
                    ui.label(format!(
                        "正在索引… {} 个文件 · {} 个匹配",
                        snapshot.indexed, snapshot.matched
                    ));
                }
                if snapshot.skipped > 0 {
                    ui.label(format!("已跳过 {} 个无法读取的条目", snapshot.skipped));
                }
                if snapshot.complete && snapshot.matched == 0 {
                    ui.label("没有匹配的文件");
                }
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() * 0.5).min(360.0))
                    .show(ui, |ui| {
                        for (index, file) in snapshot.matches.iter().enumerate() {
                            let response = ui.add(
                                egui::Button::new(&file.relative_path)
                                    .selected(Some(index) == selected)
                                    .wrap(),
                            );
                            if Some(index) == selected {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                activate = Some(file.path.clone());
                            }
                        }
                    });
                if enter && let Some(file) = selected.and_then(|index| snapshot.matches.get(index))
                {
                    activate = Some(file.path.clone());
                }
            } else if session.error.is_none() {
                ui.label("正在搜索…");
            }
            if let Some(error) = &session.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            close = ui.button("取消").clicked();
        });
        if close || modal.backdrop_response.clicked() || modal.response.should_close() {
            self.cancel();
        } else if let Some(plan) = opened {
            session.prepared = Some(plan);
            // Hand off on a modal-free pass, after this pass processed query input.
            ctx.request_discard("quick-open result committed");
            ctx.request_repaint();
        } else if let Some(path) = activate
            && let Some(search) = session.search.as_mut()
        {
            match search.reveal(path) {
                Ok(()) => {
                    session.opening = true;
                    session.error = None;
                }
                Err(error) => session.error = Some(error),
            }
        }
        None
    }
}

//! Native source editors. Note autosave and explicit file saves share document state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::notes::Notes;
use eframe::egui;

pub type EditorId = u64;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DocumentKind {
    Note,
    File,
}

const DEBOUNCE: Duration = Duration::from_millis(500);

fn syntax_luminance(color: egui::Color32) -> f32 {
    let linear = egui::ecolor::linear_f32_from_gamma_u8;
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

fn readable_syntax_color(color: egui::Color32, background: f32) -> egui::Color32 {
    let contrast = |color| {
        let foreground = syntax_luminance(color);
        (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
    };
    if contrast(color) >= 4.5 {
        return color;
    }
    let endpoint = if (background + 0.05) / 0.05 >= 1.05 / (background + 0.05) {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    // Keep the syntax hue, moving only as far toward readable ink as necessary.
    // Eight steps resolve the 8-bit channels, retaining a passing rounded color.
    let mut readable = endpoint;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..8 {
        let amount = (low + high) * 0.5;
        let candidate = color.lerp_to_gamma(endpoint, amount);
        if contrast(candidate) >= 4.5 {
            high = amount;
            readable = candidate;
        } else {
            low = amount;
        }
    }
    readable
}

struct Document {
    path: PathBuf,
    kind: DocumentKind,
    text: String,
    saved: String,
    loaded: bool,
    error: Option<String>,
    changed_at: Option<Instant>,
    save_requested: bool,
    closing: bool,
    discard: bool,
    blocked: bool,
    initial_focus: bool,
    search_open: bool,
    replace_open: bool,
    query: String,
    replacement: String,
    search_from: usize,
}

impl Document {
    fn new(path: &Path, kind: DocumentKind, notes: &Notes) -> Self {
        let content = match kind {
            DocumentKind::Note => Ok(notes.get(path).unwrap_or_default().to_owned()),
            DocumentKind::File => std::fs::read_to_string(path),
        };
        let loaded = content.is_ok();
        let (text, error) = match content {
            Ok(text) => (text, None),
            Err(error) => (
                String::new(),
                Some(format!("读取 {} 失败：{error}", path.display())),
            ),
        };
        Self {
            path: path.to_owned(),
            kind,
            saved: text.clone(),
            text,
            loaded,
            error,
            changed_at: None,
            save_requested: false,
            closing: false,
            discard: false,
            blocked: false,
            initial_focus: true,
            search_open: false,
            replace_open: false,
            query: String::new(),
            replacement: String::new(),
            search_from: 0,
        }
    }

    fn dirty(&self) -> bool {
        self.text != self.saved
    }

    fn edited(&mut self) {
        self.changed_at = Some(Instant::now());
        self.blocked = false;
        self.discard = false;
    }

    fn request_save(&mut self) {
        self.discard = false;
        self.save_requested = true;
        self.blocked = false;
    }

    fn due(&self, now: Instant) -> bool {
        self.loaded
            && (self.save_requested
                || (self.kind == DocumentKind::Note
                    && !self.blocked
                    && (self.closing
                        || self
                            .changed_at
                            .is_some_and(|at| now.duration_since(at) >= DEBOUNCE))))
    }

    fn save_file(&self) -> std::io::Result<()> {
        crate::file_io::atomic_write_text(&self.path, &self.text, Some(self.saved.as_bytes()))
    }
}

pub struct Editors {
    documents: HashMap<EditorId, Document>,
    last_error: Option<String>,
    close_cancelled: bool,
    close_all: bool,
}

impl Editors {
    pub fn new() -> Self {
        Self {
            documents: HashMap::new(),
            last_error: None,
            close_cancelled: false,
            close_all: false,
        }
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = (&Path, DocumentKind)> + Clone {
        self.documents
            .values()
            .map(|doc| (doc.path.as_path(), doc.kind))
    }

    /// Called only after reassociation validation and note persistence have succeeded.
    pub(crate) fn rebase_paths(&mut self, old: &Path, new: &Path) {
        for doc in self.documents.values_mut() {
            if let Some(path) = crate::relocation::rebased_path(&doc.path, old, new) {
                doc.path = path;
            }
        }
    }

    pub fn focus_document(&mut self, path: &Path, kind: DocumentKind) {
        if let Some(document) = self
            .documents
            .values_mut()
            .find(|document| document.path == path && document.kind == kind)
        {
            document.initial_focus = true;
        }
    }

    pub fn contains(&self, id: EditorId) -> bool {
        self.documents.contains_key(&id)
    }
    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }
    pub fn take_error(&mut self) -> Option<String> {
        self.last_error.take()
    }
    pub fn take_close_cancelled(&mut self) -> bool {
        let cancelled = std::mem::take(&mut self.close_cancelled);
        if cancelled {
            let close_all = std::mem::take(&mut self.close_all);
            for doc in self.documents.values_mut() {
                doc.closing = false;
                if close_all {
                    doc.discard = false;
                }
            }
        }
        cancelled
    }

    pub fn pending_close(&self) -> Option<EditorId> {
        self.documents.iter().find_map(|(&id, doc)| {
            (doc.closing && !doc.discard && doc.kind == DocumentKind::File && doc.dirty())
                .then_some(id)
        })
    }

    pub fn request_close(&mut self, id: EditorId) {
        if let Some(doc) = self.documents.get_mut(&id) {
            doc.closing = true;
            doc.blocked = false;
        }
    }

    pub fn request_close_all(&mut self) {
        self.close_all = true;
        for doc in self.documents.values_mut() {
            doc.closing = true;
            doc.blocked = false;
        }
    }

    pub fn clear_note(&mut self, path: &Path, notes: &mut Notes) -> std::io::Result<()> {
        notes.set(path, String::new())?;
        for doc in self.documents.values_mut() {
            if doc.kind == DocumentKind::Note && doc.path == path {
                doc.text.clear();
                doc.saved.clear();
                doc.changed_at = None;
                doc.save_requested = false;
                doc.error = None;
                doc.blocked = false;
                doc.search_from = 0;
            }
        }
        Ok(())
    }

    pub fn poll(&mut self, notes: &mut Notes, ctx: &egui::Context) -> Vec<EditorId> {
        self.poll_with(Instant::now(), ctx, |path, text| notes.set(path, text))
    }

    fn poll_with(
        &mut self,
        now: Instant,
        ctx: &egui::Context,
        mut save_note: impl FnMut(&Path, String) -> std::io::Result<()>,
    ) -> Vec<EditorId> {
        let mut closed = Vec::new();
        for (&id, doc) in &mut self.documents {
            if doc.discard || (doc.closing && (!doc.loaded || !doc.dirty())) {
                closed.push(id);
                continue;
            }
            if !doc.dirty() {
                doc.changed_at = None;
                doc.save_requested = false;
                continue;
            }
            if doc.due(now) {
                doc.save_requested = false;
                let result = match doc.kind {
                    DocumentKind::Note => save_note(&doc.path, doc.text.clone()),
                    DocumentKind::File => doc.save_file(),
                };
                match result {
                    Ok(()) => {
                        doc.saved.clone_from(&doc.text);
                        doc.changed_at = None;
                        doc.error = None;
                        doc.blocked = false;
                        if doc.closing {
                            closed.push(id);
                        }
                    }
                    Err(error) => {
                        let message = format!("保存 {} 失败：{error}", doc.path.display());
                        doc.error = Some(message.clone());
                        self.last_error = Some(message);
                        doc.blocked = true;
                        if doc.closing {
                            self.close_cancelled = true;
                        }
                        doc.closing = false;
                    }
                }
            }
            if doc.kind == DocumentKind::Note
                && !doc.blocked
                && let Some(at) = doc.changed_at
            {
                ctx.request_repaint_after(DEBOUNCE.saturating_sub(now.duration_since(at)));
            }
        }
        if self.close_all {
            if self.close_cancelled || closed.len() != self.documents.len() {
                closed.clear();
            } else {
                self.close_all = false;
            }
        }
        for id in &closed {
            self.documents.remove(id);
        }
        closed
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        id: EditorId,
        path: &Path,
        kind: DocumentKind,
        notes: &Notes,
        preferences: crate::settings::EditorPreferences,
    ) {
        let closing_all = self.close_all;
        let doc = self.documents.entry(id).or_insert_with(|| {
            let mut doc = Document::new(path, kind, notes);
            doc.closing = closing_all;
            doc
        });
        if !doc.loaded {
            if let Some(error) = &doc.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if ui.button("重试读取").clicked() {
                let closing = doc.closing;
                *doc = Document::new(path, kind, notes);
                doc.closing = closing;
            }
            return;
        }
        let editor_id = egui::Id::unique(("native_document", id));
        let search_id = egui::Id::unique(("document_search", id));
        let replacement_id = egui::Id::unique(("document_replacement", id));
        let owns_focus = ui.memory(|m| {
            m.has_focus(editor_id) || m.has_focus(search_id) || m.has_focus(replacement_id)
        });
        let text_filter = egui::EventFilter {
            escape: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        };
        let mut focus_search = false;
        let mut search_selection = None;
        let mut close_requested = false;
        if ui.is_enabled() && owns_focus {
            ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::COMMAND, egui::Key::F) {
                    doc.search_open = true;
                    focus_search = true;
                }
                if input.consume_key(egui::Modifiers::COMMAND, egui::Key::S) {
                    doc.request_save();
                }
                if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                {
                    doc.closing = true;
                    doc.blocked = false;
                    close_requested = true;
                }
            });
        }
        if close_requested {
            ui.ctx().request_repaint();
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(egui::Button::new("保存").frame_when_inactive(false))
                .clicked()
            {
                doc.request_save();
            }
            ui.weak(if doc.dirty() {
                "未保存"
            } else {
                "已保存"
            });
            ui.toggle_value(&mut doc.search_open, "查找");
        });
        if let Some(error) = &doc.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if doc.closing && doc.kind == DocumentKind::File && doc.dirty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(if doc.discard {
                    "已选择放弃；再次编辑或保存可撤销"
                } else {
                    "文件有未保存的更改"
                });
                if crate::workbench_style::primary_button(ui, "保存并关闭").clicked() {
                    doc.request_save();
                }
                if ui
                    .add(egui::Button::new("放弃更改").frame_when_inactive(false))
                    .clicked()
                {
                    doc.discard = true;
                    doc.save_requested = false;
                    ui.ctx().request_repaint();
                }
                if ui
                    .add(egui::Button::new("取消").frame_when_inactive(false))
                    .clicked()
                {
                    doc.closing = false;
                    self.close_cancelled = true;
                }
            });
        }
        if doc.search_open {
            ui.horizontal_wrapped(|ui| {
                let response = ui
                    .add(
                        egui::TextEdit::singleline(&mut doc.query)
                            .id(search_id)
                            .event_filter(text_filter)
                            .desired_width((ui.available_width() * 0.55).max(40.0))
                            .hint_text("查找（区分大小写）"),
                    )
                    .accessible_name("查找（区分大小写）");
                if focus_search {
                    response.request_focus();
                }
                if response.changed() {
                    doc.search_from = 0;
                }
                if ui
                    .add(egui::Button::new("下一个").frame_when_inactive(false))
                    .clicked()
                    && !doc.query.is_empty()
                {
                    let start = doc.search_from.min(doc.text.len());
                    let found = doc.text[start..]
                        .find(&doc.query)
                        .map(|n| start + n)
                        .or_else(|| doc.text[..start].find(&doc.query));
                    if let Some(start) = found {
                        let end = start + doc.query.len();
                        search_selection = Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(doc.text[..start].chars().count()),
                            egui::text::CCursor::new(doc.text[..end].chars().count()),
                        ));
                        doc.search_from = end;
                    }
                }
                ui.checkbox(&mut doc.replace_open, "替换");
            });
            if doc.replace_open {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut doc.replacement)
                            .id(replacement_id)
                            .event_filter(text_filter)
                            .desired_width((ui.available_width() * 0.55).max(40.0))
                            .hint_text("替换为"),
                    )
                    .accessible_name("替换为");
                    if ui
                        .add_enabled(
                            !doc.query.is_empty(),
                            egui::Button::new("全部替换").frame_when_inactive(false),
                        )
                        .clicked()
                        && doc.text.contains(&doc.query)
                    {
                        doc.text = doc.text.replace(&doc.query, &doc.replacement);
                        doc.search_from = 0;
                        doc.edited();
                    }
                });
            }
        }
        let theme = if ui.visuals().dark_mode {
            egui_extras::syntax_highlighting::CodeTheme::dark(preferences.font_size)
        } else {
            egui_extras::syntax_highlighting::CodeTheme::light(preferences.font_size)
        };
        let language = if doc.kind == DocumentKind::Note {
            "md"
        } else {
            doc.path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("txt")
        };
        let wrap = preferences.wrap;
        let available = ui.available_size().max(egui::vec2(1.0, 1.0));
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
            let mut job = egui_extras::syntax_highlighting::highlight(
                ui.ctx(),
                ui.style(),
                &theme,
                text.as_str(),
                language,
            );
            // Bundled syntax themes can be too faint on the actual workbench
            // surface (notably SolarizedLight's green/yellow tokens on white).
            let background = syntax_luminance(ui.visuals().text_edit_bg_color());
            for section in &mut job.sections {
                section.format.color = readable_syntax_color(section.format.color, background);
            }
            job.wrap.max_width = if wrap { width } else { f32::INFINITY };
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let mut output = egui::ScrollArea::new([!wrap, true])
            .id_salt(("document_scroll", id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut output = egui::TextEdit::multiline(&mut doc.text)
                    .id(editor_id)
                    .code_editor()
                    .event_filter(egui::EventFilter {
                        tab: true,
                        ..text_filter
                    })
                    .font(egui::FontId::monospace(preferences.font_size))
                    .desired_width((available.x - 8.0).max(1.0))
                    .min_size(egui::vec2(
                        (available.x - 8.0).max(1.0),
                        (available.y - 8.0).max(1.0),
                    ))
                    .layouter(&mut layouter)
                    .show(ui);
                if let Some(range) = search_selection {
                    output.state.cursor.set_char_range(Some(range));
                    output.state.clone().store(ui.ctx(), editor_id);
                    output.response.request_focus();
                    let start = output.galley.pos_from_cursor(range.primary);
                    let end = output.galley.pos_from_cursor(range.secondary);
                    ui.scroll_to_rect(
                        start.union(end).translate(output.galley_pos.to_vec2()),
                        Some(egui::Align::Center),
                    );
                }
                output
            })
            .inner;
        *output.response = (*output.response).clone().accessible_name("文档内容");
        if doc.initial_focus && ui.is_enabled() {
            if !focus_search {
                output.response.request_focus();
            }
            doc.initial_focus = false;
        }
        if output.response.changed() {
            // Search offsets are bytes; resetting avoids slicing across a changed UTF-8 boundary.
            doc.search_from = 0;
            doc.edited();
        }
        if doc.save_requested {
            ui.ctx().request_repaint();
        }
        if doc.kind == DocumentKind::Note && !doc.blocked && doc.changed_at.is_some() {
            ui.ctx().request_repaint_after(DEBOUNCE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirty_note() -> Document {
        let directory = tempfile::tempdir().unwrap();
        let mut doc = Document::new(
            Path::new("note"),
            DocumentKind::Note,
            &Notes::from_file(directory.path().join("notes.json")),
        );
        doc.saved = "old".into();
        doc.text = "new".into();
        doc.edited();
        doc
    }

    #[test]
    fn hidden_note_saves_after_debounce() {
        let mut editors = Editors::new();
        let doc = dirty_note();
        let now = doc.changed_at.unwrap() + DEBOUNCE;
        editors.documents.insert(1, doc);
        let mut saved = None;
        editors.poll_with(now, &egui::Context::default(), |_, text| {
            saved = Some(text);
            Ok(())
        });
        assert_eq!(saved.as_deref(), Some("new"));
        assert!(!editors.documents[&1].dirty());
    }

    #[test]
    fn closing_note_flushes_before_debounce() {
        let mut editors = Editors::new();
        editors.documents.insert(1, dirty_note());
        editors.request_close(1);
        let mut saved = None;
        let closed = editors.poll_with(Instant::now(), &egui::Context::default(), |_, text| {
            saved = Some(text);
            Ok(())
        });
        assert_eq!(saved.as_deref(), Some("new"));
        assert_eq!(closed, vec![1]);
        assert!(editors.is_empty());
    }

    #[test]
    fn failed_close_retains_text_and_explicit_retry() {
        let mut editors = Editors::new();
        editors.documents.insert(1, dirty_note());
        editors.request_close(1);
        let ctx = egui::Context::default();
        assert!(
            editors
                .poll_with(Instant::now(), &ctx, |_, _| Err(std::io::Error::other(
                    "failure"
                )))
                .is_empty()
        );
        assert_eq!(editors.documents[&1].text, "new");
        assert!(editors.take_close_cancelled());
        editors.poll_with(Instant::now() + DEBOUNCE, &ctx, |_, _| {
            panic!("no automatic retry")
        });
        editors.request_close(1);
        assert_eq!(
            editors.poll_with(Instant::now(), &ctx, |_, _| Ok(())),
            vec![1]
        );
    }

    #[test]
    fn dirty_file_close_waits_for_decision() {
        let mut editors = Editors::new();
        let mut doc = dirty_note();
        doc.kind = DocumentKind::File;
        editors.documents.insert(1, doc);
        editors.request_close(1);
        assert!(
            editors
                .poll_with(
                    Instant::now() + DEBOUNCE,
                    &egui::Context::default(),
                    |_, _| panic!("file is not a note")
                )
                .is_empty()
        );
        assert_eq!(editors.documents[&1].text, "new");
    }

    #[test]
    fn file_save_refuses_external_changes_and_preserves_buffer() {
        let directory = std::env::temp_dir().join(format!(
            "filemindmap-editor-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("sample.md");
        std::fs::write(&path, "external").unwrap();
        let mut doc = dirty_note();
        doc.kind = DocumentKind::File;
        doc.path = path.clone();
        assert!(doc.save_file().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external");
        assert_eq!(doc.text, "new");
        std::fs::write(&path, "old").unwrap();
        doc.save_file().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        std::fs::remove_dir_all(directory).unwrap();
    }
}

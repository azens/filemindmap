use std::{
    path::Path,
    time::{Duration, Instant},
};

use crate::{
    session::{SessionState, SessionStore},
    settings::Preferences,
    workspace::Workspace,
};

pub struct SessionPersistence {
    store: SessionStore,
    state: SessionState,
    dirty_since: Option<Instant>,
    layout_dirty: bool,
    error: Option<String>,
    notice: Option<String>,
    quit_pending: bool,
    notice_height: f32,
}

impl SessionPersistence {
    pub fn new(
        store: SessionStore,
        state: SessionState,
        initially_dirty: bool,
        error: Option<String>,
    ) -> Self {
        Self {
            store,
            state,
            dirty_since: initially_dirty.then(Instant::now),
            layout_dirty: false,
            error,
            notice: None,
            quit_pending: false,
            notice_height: 0.0,
        }
    }

    pub fn observe(&mut self, root: &Path, ui_scale: f32, layout_changed: bool) {
        let metadata_changed = self.state.root != root || self.state.ui_scale != ui_scale;
        if self.state.root != root {
            root.clone_into(&mut self.state.root);
        }
        self.state.ui_scale = ui_scale;
        self.layout_dirty |= layout_changed;
        if metadata_changed || layout_changed {
            self.dirty_since = Some(Instant::now());
        }
    }

    pub fn observe_preferences(&mut self, preferences: Preferences) {
        if self.state.preferences != preferences {
            self.state.preferences = preferences;
            self.dirty_since = Some(Instant::now());
        }
    }

    pub fn tick(&mut self, workspace: &Workspace, ctx: &eframe::egui::Context) {
        if self.error.is_some() {
            return;
        }
        let Some(since) = self.dirty_since else {
            return;
        };
        let remaining = Duration::from_millis(500).saturating_sub(since.elapsed());
        if !remaining.is_zero() {
            ctx.request_repaint_after(remaining);
            return;
        }
        if self.write_state(workspace, false).is_err() {
            ctx.request_repaint();
        }
    }

    pub fn save_current(
        &mut self,
        root: &Path,
        workspace: &Workspace,
        ui_scale: f32,
    ) -> Result<(), String> {
        self.observe(root, ui_scale, false);
        self.write_state(workspace, true)
    }

    fn write_state(&mut self, workspace: &Workspace, force_layout: bool) -> Result<(), String> {
        if force_layout || self.layout_dirty {
            self.state.workspace = workspace.snapshot();
        }
        self.layout_dirty = false;
        self.dirty_since = None;
        let result = self.store.save(&self.state);
        self.error = result.as_ref().err().cloned();
        result
    }

    pub fn prepare_close(&mut self, root: &Path, workspace: &Workspace, ui_scale: f32) -> bool {
        if self.save_current(root, workspace, ui_scale).is_ok() {
            true
        } else {
            self.quit_pending = true;
            false
        }
    }

    pub fn cancel_close(&mut self) {
        self.quit_pending = false;
    }

    pub fn status_ui(
        &mut self,
        ui: &mut eframe::egui::Ui,
        root: &Path,
        workspace: &Workspace,
        ui_scale: f32,
    ) -> bool {
        use eframe::egui;
        enum Action {
            None,
            Retry,
            Reset,
            Quit,
            Dismiss,
        }
        if self.error.is_none() && self.notice.is_none() {
            return false;
        }
        let mut action = Action::None;
        let response = egui::Panel::bottom("session_status").show(ui, |ui| {
            if let Some(error) = &self.error {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "工作区配置问题：原配置未被覆盖",
                );
                ui.add(egui::Label::new(error).wrap());
                ui.horizontal_wrapped(|ui| {
                    if ui.button("重试保存工作区").clicked() {
                        action = Action::Retry;
                    }
                    if ui.button("备份并重置配置").clicked() {
                        action = Action::Reset;
                    }
                    if self.quit_pending && ui.button("不保存工作区，继续退出").clicked()
                    {
                        action = Action::Quit;
                    }
                });
            } else if let Some(notice) = &self.notice {
                ui.add(egui::Label::new(notice).wrap());
                if ui.small_button("关闭提示").clicked() {
                    action = Action::Dismiss;
                }
            }
        });
        let height = response.response.rect.height();
        if (height - self.notice_height).abs() > 0.5 {
            self.notice_height = height;
            ui.ctx().request_repaint();
        }
        match action {
            Action::None => return false,
            Action::Dismiss => {
                self.notice = None;
                return false;
            }
            Action::Quit => {
                self.quit_pending = false;
                return true;
            }
            Action::Retry => {
                let result = self
                    .store
                    .load()
                    .and_then(|_| self.save_current(root, workspace, ui_scale));
                if let Err(error) = result {
                    self.error = Some(error);
                    return false;
                }
            }
            Action::Reset => {
                self.observe(root, ui_scale, false);
                self.state.workspace = workspace.snapshot();
                match self.store.backup_and_reset(&self.state) {
                    Ok(backup) => {
                        self.error = None;
                        self.notice = Some(format!("原配置已备份：{}", backup.display()));
                        self.dirty_since = None;
                        self.layout_dirty = false;
                    }
                    Err(error) => {
                        self.error = Some(error);
                        return false;
                    }
                }
            }
        }
        std::mem::take(&mut self.quit_pending)
    }
}

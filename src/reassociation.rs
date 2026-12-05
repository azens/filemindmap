//! Explicit recovery when an external move cannot be identified reliably.
use std::path::{Path, PathBuf};

use eframe::egui;

#[derive(Default)]
pub struct Dialog {
    open: bool,
    original: String,
    destination: String,
    error: Option<String>,
}

impl Dialog {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, original: Option<&Path>) {
        self.original = original
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        self.destination.clear();
        self.error = None;
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn report_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        notes: &crate::notes::Notes,
    ) -> Option<(PathBuf, PathBuf)> {
        if !self.open {
            return None;
        }
        let mut request = None;
        let modal = egui::Modal::new(egui::Id::unique("reassociate_paths")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.0).clamp(1.0, 480.0));
            ui.horizontal(|ui| {
                ui.heading("重新关联");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("关闭关联").clicked() {
                        self.open = false;
                    }
                });
            });
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 130.0).max(30.0))
                .show(ui, |ui| {
                    ui.label("将原路径的备注和打开的标签关联到已移动的文件或目录。不会移动文件，也不会修改文件正文。");
                    ui.menu_button("选择已有备注路径", |ui| {
                        let mut paths: Vec<_> = notes.paths().collect();
                        paths.sort_unstable();
                        egui::ScrollArea::vertical().max_height(160.0).show_rows(
                            ui, ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y,
                            paths.len(), |ui, rows| {
                                for path in &paths[rows] {
                                    if ui.button(path.to_string_lossy()).clicked() {
                                        self.original = path.display().to_string();
                                        ui.close();
                                    }
                                }
                            },
                        );
                        if paths.is_empty() {
                            ui.weak("没有已保存的备注；仍可输入打开标签的原路径");
                        }
                    });
                    ui.label("原路径（完整路径）");
                    ui.add(egui::TextEdit::singleline(&mut self.original).desired_width(ui.available_width()))
                        .accessible_name("关联原路径");
                    ui.label("现有目标路径（完整路径）");
                    ui.add(egui::TextEdit::singleline(&mut self.destination).desired_width(ui.available_width()))
                        .accessible_name("关联目标路径");
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                });
            if ui.button("确认重新关联").clicked() {
                let original = PathBuf::from(crate::expand_tilde(&self.original));
                let destination = PathBuf::from(crate::expand_tilde(&self.destination));
                if original.is_absolute() && destination.is_absolute()
                    && !destination.components().any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    request = Some((original, destination.components().collect()));
                } else {
                    self.error = Some("请输入完整的绝对路径；目标不能包含 ..".to_owned());
                }
            }
        });
        if modal.should_close() {
            self.open = false;
        }
        request
    }
}

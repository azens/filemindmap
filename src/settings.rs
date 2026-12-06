use eframe::egui;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeSel {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeSel {
    pub fn pref(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StyleSel {
    #[default]
    HandDrawn,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EditorPreferences {
    pub wrap: bool,
    pub font_size: f32,
}

impl Default for EditorPreferences {
    fn default() -> Self {
        Self {
            wrap: true,
            font_size: 14.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preferences {
    pub theme: ThemeSel,
    #[serde(default)]
    pub style: StyleSel,
    pub watch_on: bool,
    pub show_hidden: bool,
    pub max_children: usize,
    pub editor: EditorPreferences,
}

impl Default for Preferences {
    fn default() -> Self {
        let scan = crate::tree::ScanOpts::default();
        Self {
            theme: ThemeSel::System,
            style: StyleSel::default(),
            watch_on: true,
            show_hidden: scan.show_hidden,
            max_children: scan.max_children,
            editor: EditorPreferences::default(),
        }
    }
}

impl Preferences {
    pub fn validate(&self) -> Result<(), String> {
        if !(4..=120).contains(&self.max_children) {
            return Err("Invalid session directory item limit; expected 4 through 120".into());
        }
        if !self.editor.font_size.is_finite() || !(10.0..=24.0).contains(&self.editor.font_size) {
            return Err("Invalid session editor font size; expected 10 through 24".into());
        }
        Ok(())
    }
}

pub fn show(ctx: &egui::Context, open: &mut bool, prefs: &mut Preferences, scale: &mut f32) {
    if !*open {
        return;
    }
    let available = ctx.content_rect().size();
    let width = (available.x - 48.0).clamp(1.0, 480.0);
    let height = (available.y - 144.0).clamp(1.0, 560.0);
    let mut close = false;
    let id = egui::Id::unique("workbench_settings");
    let modal = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).default_size(egui::vec2(width, height + 64.0)))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading("设置");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui
                        .add(egui::Button::new("关闭设置").frame_when_inactive(false))
                        .clicked();
                });
            });
            egui::ComboBox::from_label("界面缩放")
                .width(ui.available_width().min(128.0))
                .selected_text(format!("界面 {:.0}%", *scale * 100.0))
                .show_ui(ui, |ui| {
                    for value in [0.8, 1.0, 1.25, 1.5, 2.0] {
                        ui.selectable_value(scale, value, format!("{:.0}%", value * 100.0));
                    }
                });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("settings_content")
                .max_width(width)
                .max_height(height)
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let group = egui::Frame::group(ui.style())
                        .fill(ui.visuals().panel_fill)
                        .corner_radius(6)
                        .inner_margin(12);
                    group.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new("外观").strong());
                        ui.label("界面风格");
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(&mut prefs.style, StyleSel::HandDrawn, "手绘");
                            ui.selectable_value(&mut prefs.style, StyleSel::Neutral, "简约");
                        });
                        ui.label("明暗");
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(&mut prefs.theme, ThemeSel::Dark, "暗色");
                            ui.selectable_value(&mut prefs.theme, ThemeSel::Light, "亮色");
                            ui.selectable_value(&mut prefs.theme, ThemeSel::System, "系统");
                        });
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new("界面缩放不改变导图缩放或文档字号").weak(),
                            )
                            .wrap(),
                        );
                    });
                    group.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new("文件与扫描").strong());
                        ui.checkbox(&mut prefs.watch_on, "自动更新");
                        ui.checkbox(&mut prefs.show_hidden, "隐藏文件");
                        let limit_label =
                            ui.add(egui::Label::new("每层数量 · 每个目录最多显示项数").wrap());
                        ui.spacing_mut().slider_width =
                            (ui.available_width() - 64.0).clamp(16.0, 220.0);
                        ui.add(egui::Slider::new(&mut prefs.max_children, 4..=120))
                            .labelled_by(limit_label.id);
                    });
                    group.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new("编辑器").strong());
                        ui.weak("对所有文件与备注生效");
                        ui.checkbox(&mut prefs.editor.wrap, "自动换行");
                        let font_label = ui.label("字号");
                        ui.spacing_mut().slider_width =
                            (ui.available_width() - 64.0).clamp(16.0, 220.0);
                        ui.add(egui::Slider::new(&mut prefs.editor.font_size, 10.0..=24.0))
                            .labelled_by(font_label.id);
                    });
                });
        });
    if modal.should_close() || close {
        *open = false;
    }
}

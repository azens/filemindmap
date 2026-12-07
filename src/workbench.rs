use std::{borrow::Cow, path::PathBuf};

use eframe::egui;

use crate::{App, expand_tilde, settings};

impl App {
    pub(super) fn preferences(&self) -> settings::Preferences {
        settings::Preferences {
            theme: self.theme,
            style: self.style,
            watch_on: self.watch_on,
            show_hidden: self.opts.show_hidden,
            max_children: self.opts.max_children,
            editor: self.editor_preferences,
        }
    }

    pub(super) fn modal_open(&self) -> bool {
        self.settings_open
            || self.directory_open
            || self.details_open
            || self.reassociation.is_open()
    }

    pub(super) fn open_settings(&mut self, ctx: &egui::Context) {
        self.modal_return_focus = ctx.memory(|memory| memory.focused());
        self.quick_open.cancel();
        self.menu = None;
        self.directory_open = false;
        self.details_open = false;
        self.reassociation.close();
        self.settings_open = true;
    }

    pub(super) fn command_bar(
        &mut self,
        ui: &mut egui::Ui,
        lead: f32,
        modal_at_start: bool,
        previous_focus: Option<egui::Id>,
    ) -> f32 {
        let ctx = ui.ctx().clone();
        let frame =
            egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 2));
        let response = egui::Panel::top("bar")
            .resizable(false)
            .frame(frame)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 2.0);
                ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
                ui.spacing_mut().interact_size.y = 24.0;
                if self.closing_window || self.modal_open() || modal_at_start {
                    ui.disable();
                }
                // Ghost controls stay compact; input fields elsewhere retain their borders.
                ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
                ui.horizontal(|ui| {
                    // Keep room for native traffic lights even below 100% interface scale.
                    ui.set_min_height(32.0 / ctx.zoom_factor());
                    ui.add_space(lead);
                    if crate::workbench_style::primary_button(ui, "打开")
                        .on_hover_text("切换工作区文件夹")
                        .clicked()
                    {
                        self.modal_return_focus = previous_focus;
                        self.directory_open = true;
                        self.quick_open.cancel();
                        self.reassociation.close();
                        self.menu = None;
                    }
                    if ui
                        .add(egui::Button::new("快速打开").frame_when_inactive(false))
                        .on_hover_text("按名称或路径打开文件（Ctrl/Cmd+P）")
                        .clicked()
                    {
                        self.quick_open.open(&ctx, &self.root, self.opts);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new("设置").frame_when_inactive(false))
                            .on_hover_text("工作台偏好（Ctrl/Cmd+,）")
                            .clicked()
                        {
                            self.open_settings(&ctx);
                            self.modal_return_focus = previous_focus;
                        }
                        ui.menu_button("更多", |ui| {
                            ui.weak("导图");
                            if ui.button("重扫").clicked() {
                                self.reload();
                                ui.close();
                            }
                            if ui.button("收起").clicked() {
                                self.collapse_all();
                                ui.close();
                            }
                            if ui.button("适配导图").clicked() {
                                self.request_fit = true;
                                ui.close();
                            }
                            ui.separator();
                            ui.weak("选中节点");
                            if ui
                                .add_enabled(self.selected.is_some(), egui::Button::new("备注"))
                                .on_hover_text("Ctrl/Cmd+E")
                                .clicked()
                            {
                                self.pending_note = self.selected.clone();
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    self.selected.as_ref().is_some_and(|path| path.is_file()),
                                    egui::Button::new("编辑文件"),
                                )
                                .on_hover_text("Ctrl/Cmd+O")
                                .clicked()
                            {
                                self.pending_file = self.selected.clone();
                                ui.close();
                            }
                            if ui.button("重新关联文件…").clicked() {
                                self.reassociation.open(self.selected.as_deref());
                                self.modal_return_focus = previous_focus;
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("工作区信息与快捷键").clicked() {
                                self.modal_return_focus = previous_focus;
                                self.details_open = true;
                                self.reassociation.close();
                                ui.close();
                            }
                        });
                        if ui.available_width() > 220.0 {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        self.root
                                            .file_name()
                                            .unwrap_or(self.root.as_os_str())
                                            .to_string_lossy(),
                                    )
                                    .strong(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(self.root.to_string_lossy());
                        }
                    });
                });
                self.navigation_row(ui);
            });
        response.response.rect.height()
    }

    fn navigation_row(&mut self, ui: &mut egui::Ui) {
        let mut request = None;
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.navigation.can_back(),
                    egui::Button::new("后退").frame_when_inactive(false),
                )
                .on_hover_text("返回上一个工作区（Alt+←）")
                .clicked()
            {
                request = Some(crate::navigation::Request::Back);
            }
            if ui
                .add_enabled(
                    self.navigation.can_forward(),
                    egui::Button::new("前进").frame_when_inactive(false),
                )
                .on_hover_text("前往下一个工作区（Alt+→）")
                .clicked()
            {
                request = Some(crate::navigation::Request::Forward);
            }
            let ancestors: Vec<_> = self.root.ancestors().collect();
            egui::ScrollArea::horizontal()
                .id_salt("directory_breadcrumbs")
                .auto_shrink([false, true])
                .max_height(ui.spacing().interact_size.y)
                .stick_to_right(true)
                .show(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.horizontal(|ui| {
                        for (index, ancestor) in ancestors.iter().rev().enumerate() {
                            if index > 0 {
                                ui.weak("›");
                            }
                            let label = ancestor
                                .file_name()
                                .unwrap_or(ancestor.as_os_str())
                                .to_string_lossy();
                            let current = *ancestor == self.root;
                            let response = ui
                                .push_id(ancestor, |ui| {
                                    ui.add_enabled(
                                        !current,
                                        egui::Button::new(label).frame_when_inactive(false),
                                    )
                                })
                                .inner
                                .on_hover_text(format!(
                                    "{}：{}",
                                    if current {
                                        "当前工作区"
                                    } else {
                                        "切换工作区"
                                    },
                                    ancestor.display()
                                ));
                            if response.clicked() {
                                request =
                                    Some(crate::navigation::Request::Open(ancestor.to_path_buf()));
                            }
                        }
                    });
                });
        });
        if let Some(request) = request {
            self.navigate_root(request);
        }
    }

    pub(super) fn status_bar(
        &mut self,
        ui: &mut egui::Ui,
        modal_at_start: bool,
        previous_focus: Option<egui::Id>,
    ) {
        let scale = ui.ctx().zoom_factor();
        let frame =
            egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 2));
        egui::Panel::bottom("status")
            .resizable(false)
            .frame(frame)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 2.0);
                ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
                ui.spacing_mut().interact_size.y = 18.0;
                if self.modal_open() || modal_at_start {
                    ui.disable();
                }
                ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.weak(format!("界面 {:.0}%", scale * 100.0));
                        if ui.available_width() > 280.0 {
                            ui.separator();
                            ui.weak(if self.watch_on {
                                "自动更新"
                            } else {
                                "手动更新"
                            });
                        }
                        let hovered = self.hover.and_then(|index| self.graph.nodes.get(index));
                        if let Some(node) = hovered.filter(|node| node.omitted > 0) {
                            if ui.available_width() > 320.0 {
                                ui.weak(format!("另有 {} 项省略", node.omitted));
                            }
                        } else if ui.available_width() > 430.0 {
                            ui.separator();
                            ui.weak(format!("已加载 {} 个节点", self.node_count));
                        }
                        if ui
                            .add(egui::Button::new("详情").small().frame_when_inactive(false))
                            .clicked()
                        {
                            self.modal_return_focus = previous_focus;
                            self.details_open = true;
                        }
                        let path = hovered
                            .map(|node| node.path.as_path())
                            .or(self.selected.as_deref())
                            .unwrap_or(&self.root);
                        let text = self
                            .error
                            .as_deref()
                            .map(Cow::Borrowed)
                            .unwrap_or_else(|| path.to_string_lossy());
                        let color = if self.error.is_some() {
                            ui.visuals().error_fg_color
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width().max(1.0), ui.spacing().interact_size.y),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(text.as_ref()).color(color),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(text.as_ref());
                            },
                        );
                    });
                });
            });
    }

    pub(super) fn modal_ui(&mut self, ctx: &egui::Context) {
        let was_open = self.modal_open();
        let previous = self.preferences();
        let mut preferences = previous;
        let mut scale = ctx.zoom_factor();
        settings::show(ctx, &mut self.settings_open, &mut preferences, &mut scale);
        if preferences != previous {
            self.theme = preferences.theme;
            self.style = preferences.style;
            self.editor_preferences = preferences.editor;
            self.apply_theme(ctx);
            if previous.watch_on != preferences.watch_on {
                self.watch_on = preferences.watch_on;
                self.restart_watcher();
            }
            if previous.show_hidden != preferences.show_hidden
                || previous.max_children != preferences.max_children
            {
                self.opts.show_hidden = preferences.show_hidden;
                self.opts.max_children = preferences.max_children;
                self.scan_reload_pending = true;
            }
        }
        // Sliders can emit many values in one drag; scan once when the interaction ends.
        if self.scan_reload_pending && !ctx.input(|input| input.pointer.any_down()) {
            self.scan_reload_pending = false;
            self.reload();
        }
        if scale != ctx.zoom_factor() {
            ctx.set_zoom_factor(scale);
        }
        if self.directory_open {
            let mut close = false;
            let modal = egui::Modal::new(egui::Id::unique("open_directory")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(1.0, 480.0));
                ui.heading("打开工作区");
                ui.weak("输入文件夹路径");
                let response = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.path_input)
                            .desired_width(ui.available_width())
                            .hint_text("~/Projects"),
                    )
                    .accessible_name("文件夹路径");
                let submit =
                    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                ui.horizontal_wrapped(|ui| {
                    if crate::workbench_style::primary_button(ui, "打开文件夹").clicked() || submit
                    {
                        let path = PathBuf::from(expand_tilde(self.path_input.trim()));
                        if self.change_root(path) {
                            close = true;
                        }
                    }
                    if ui
                        .add(egui::Button::new("取消打开").frame_when_inactive(false))
                        .clicked()
                    {
                        close = true;
                    }
                });
                if let Some(error) = &self.error {
                    ui.add(egui::Label::new(error).wrap());
                }
            });
            if close || modal.should_close() {
                self.directory_open = false;
            }
        }
        if self.details_open {
            let mut close = false;
            let modal = egui::Modal::new(egui::Id::unique("workspace_details")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(1.0, 520.0));
                ui.heading("工作区信息");
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 160.0).max(40.0))
                    .show(ui, |ui| {
                        ui.weak("工作区目录");
                        ui.add(egui::Label::new(self.root.to_string_lossy()).wrap());
                        if let Some(path) = &self.selected {
                            ui.weak("选中路径");
                            ui.add(egui::Label::new(path.to_string_lossy()).wrap());
                        }
                        if let Some(error) = &self.error {
                            ui.colored_label(ui.visuals().error_fg_color, "操作未完成");
                            ui.add(egui::Label::new(error).wrap());
                        }
                        ui.separator();
                        ui.label("Ctrl/Cmd+P 快速打开 · Ctrl/Cmd+, 设置");
                        ui.label("Ctrl/Cmd+O 编辑选中文件 · Ctrl/Cmd+E 备注");
                        ui.label("Ctrl/Cmd+S 保存 · Ctrl/Cmd+F 查找");
                        ui.label("单击展开目录 · 双击目录设为根 · 右键打开原始目录 · 空格预览");
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(egui::Button::new("复制目录路径").frame_when_inactive(false))
                        .clicked()
                    {
                        ctx.copy_text(self.root.display().to_string());
                    }
                    if ui
                        .add(egui::Button::new("关闭信息").frame_when_inactive(false))
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
            if close || modal.should_close() {
                self.details_open = false;
            }
        }
        if was_open && !self.modal_open() {
            if let Some(id) = self.modal_return_focus.take() {
                ctx.memory_mut(|memory| memory.request_focus(id));
            }
            ctx.request_repaint();
        }
    }
}

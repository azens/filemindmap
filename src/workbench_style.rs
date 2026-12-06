use eframe::egui::{self, Color32, CornerRadius, Margin, Stroke};

pub fn install(ctx: &egui::Context) {
    let installed = ctx.data_mut(|data| {
        let id = egui::Id::unique("workbench_style_installed");
        if data.get_temp::<bool>(id).unwrap_or(false) {
            true
        } else {
            data.insert_temp(id, true);
            false
        }
    });
    if installed {
        return;
    }

    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            let dark = theme == egui::Theme::Dark;
            let palette = crate::palette(dark);
            let primary = palette.selection;

            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.interact_size = egui::vec2(40.0, 28.0);
            style.spacing.window_margin = Margin::same(12);
            style.spacing.menu_margin = Margin::same(6);

            let visuals = &mut style.visuals;
            visuals.panel_fill = palette.canvas;
            visuals.window_fill = palette.node_fill;
            visuals.extreme_bg_color = palette.canvas;
            visuals.faint_bg_color = palette.badge_fill;
            visuals.text_edit_bg_color = Some(palette.node_fill);
            visuals.override_text_color = None;
            visuals.weak_text_color = Some(palette.meta);
            visuals.hyperlink_color = primary;
            visuals.window_corner_radius = CornerRadius::same(6);
            visuals.menu_corner_radius = CornerRadius::same(6);
            visuals.window_stroke = Stroke::new(1.0, palette.stroke);
            visuals.selection.bg_fill = if dark {
                Color32::from_gray(64)
            } else {
                Color32::from_gray(212)
            };
            visuals.selection.stroke = Stroke::new(1.0, palette.text);
            visuals.text_cursor.stroke = Stroke::new(1.5, primary);

            let widgets = &mut visuals.widgets;
            for widget in [
                &mut widgets.noninteractive,
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
                &mut widgets.open,
            ] {
                widget.corner_radius = CornerRadius::same(6);
                widget.bg_fill = palette.node_fill;
                widget.weak_bg_fill = palette.node_fill;
                widget.bg_stroke = Stroke::new(1.0, palette.stroke);
                widget.fg_stroke = Stroke::new(1.0, palette.text);
                widget.expansion = 0.0;
            }
            widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            // Rails need a distinct surface; quiet buttons still use weak_bg_fill.
            widgets.inactive.bg_fill = palette.badge_fill;
            widgets.hovered.bg_fill = palette.badge_fill;
            widgets.hovered.weak_bg_fill = palette.badge_fill;
            widgets.hovered.bg_stroke = Stroke::new(1.0, palette.stroke);
            widgets.active.bg_fill = palette.badge_fill;
            widgets.active.weak_bg_fill = palette.badge_fill;
            widgets.active.bg_stroke = Stroke::new(1.5, primary);
            widgets.open.bg_fill = palette.badge_fill;
            widgets.open.weak_bg_fill = palette.badge_fill;
            widgets.open.bg_stroke = Stroke::new(1.0, palette.stroke);
        });
    }
}

/// A high-emphasis native action, with inverse ink in both themes.
pub(crate) fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.scope(|ui| {
        let dark = ui.visuals().dark_mode;
        let palette = crate::palette(dark);
        let foreground = Color32::from_gray(if dark { 23 } else { 250 });
        let hovered = Color32::from_gray(if dark { 212 } else { 38 });
        let widgets = &mut ui.visuals_mut().widgets;
        for widget in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            widget.bg_fill = palette.selection;
            widget.weak_bg_fill = palette.selection;
            widget.bg_stroke = Stroke::new(1.0, palette.selection);
            widget.fg_stroke = Stroke::new(1.0, foreground);
        }
        widgets.hovered.bg_fill = hovered;
        widgets.hovered.weak_bg_fill = hovered;
        widgets.active.bg_fill = hovered;
        widgets.active.weak_bg_fill = hovered;
        widgets.active.bg_stroke = Stroke::new(1.5, palette.meta);
        ui.button(egui::RichText::new(label).color(foreground))
    })
    .inner
}

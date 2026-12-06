//! End-to-end dock interactions against the real eframe application.
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Pos2, Rect, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use tempfile::TempDir;

use crate::{App, notes::Notes};

const ORIGINAL: &str = "alpha document\nretained across docking\n";
const EDITED: &str = "unsaved alpha document\nretained across docking\n";

fn fixture() -> (TempDir, Harness<'static, App>) {
    fixture_at(vec2(1400.0, 880.0), 1.0)
}

fn fixture_at(size: egui::Vec2, pixels_per_point: f32) -> (TempDir, Harness<'static, App>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let notes_file = directory.path().join("notes.json");
    std::fs::write(root.join("alpha.txt"), ORIGINAL).unwrap();
    std::fs::write(root.join("beta.txt"), "beta document\n").unwrap();
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(pixels_per_point)
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = App::new(root.clone());
            app.pending_file = Some(root.join("alpha.txt"));
            app.notes = Notes::from_file(notes_file);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    harness.run();
    (directory, harness)
}

fn replace(harness: &mut Harness<'_, App>, old: &str, new: &str) {
    let editor = harness.get_by_role_and_label(egui::Role::MultilineTextInput, "文档内容");
    assert_eq!(editor.value().as_deref(), Some(old));
    editor.click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(new.to_owned()));
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some(new)
    );
}

pub(super) fn drag(harness: &mut Harness<'_, App>, label: &str, destination: Pos2) {
    let start = harness.get_by_label(label).rect().center();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + vec2(12.0, 12.0));
    harness.step();
    harness.hover_at(destination);
    harness.step();
    harness.drop_at(destination);
    harness.run();
}

fn save(harness: &mut Harness<'_, App>, file: &Path, expected: &str) {
    harness.get_by_label("保存").click();
    harness.run();
    assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
}

pub(super) fn capture<State>(harness: &mut Harness<'_, State>, name: &str) {
    if let Some(directory) = std::env::var_os("FMM_UI_CAPTURE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let raw = harness.render().expect("render actual workspace");
        raw.save(directory.join(format!("{name}.png"))).unwrap();
        // kittest clears to transparent, unlike the native renderer. Retain the
        // unmodified RGBA evidence, and back this explicitly headless composite
        // with the exact same clear color as App::clear_color.
        let clear = crate::theme_clear_color(&harness.ctx.global_style().visuals);
        let mut composited = image::RgbaImage::from_pixel(
            raw.width(),
            raw.height(),
            image::Rgba(clear.map(|channel| (channel * 255.0).round() as u8)),
        );
        image::imageops::overlay(&mut composited, &raw, 0, 0);
        composited
            .save(directory.join(format!("{name}-composited-headless.png")))
            .unwrap();
    }
}

#[test]
fn dragging_document_between_panes_preserves_unsaved_content() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    replace(&mut harness, ORIGINAL, EDITED);
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.txt")).unwrap(),
        ORIGINAL
    );

    // A tab-bar drop moves the editor into the map's tab group.
    let map = harness.get_by_label("思维导图").rect();
    drag(
        &mut harness,
        "alpha.txt",
        map.right_center() + vec2(8.0, 0.0),
    );
    let moved = harness.get_by_label("alpha.txt").rect();
    assert!((moved.top() - harness.get_by_label("思维导图").rect().top()).abs() < 2.0);
    harness.get_by_value(EDITED);

    // Dropping near the lower edge splits the editor out beneath the map.
    let content = harness.get_by_value(EDITED).rect();
    drag(
        &mut harness,
        "alpha.txt",
        egui::pos2(content.center().x, content.bottom() - 12.0),
    );
    let split = harness.get_by_label("alpha.txt").rect();
    assert!(split.top() > harness.get_by_label("思维导图").rect().bottom() + 20.0);
    harness.get_by_value(EDITED);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        EDITED,
    );
    assert!(
        harness.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text)
                if text.galley.text() == "workspace"
                && clipped.clip_rect.expand(1.0).contains_rect(text.visual_bounding_rect()))
        }),
        "splitting the workspace must keep the map's root label visible"
    );
    capture(&mut harness, "workspace-docked");
}

#[test]
fn inactive_tab_restores_document_and_undo_after_reordering() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    // Opening fixture files uses the same pending-open seam as the app toolbar.
    harness.state_mut().pending_file = Some(directory.path().join("workspace/beta.txt"));
    harness.run();
    harness.get_by_label("alpha.txt").click();
    harness.run();
    replace(&mut harness, ORIGINAL, EDITED);
    harness.get_by_label("beta.txt").click();
    harness.run();
    assert_eq!(
        harness
            .get_by_label("文档内容")
            .accesskit_node()
            .value()
            .as_deref(),
        Some("beta document\n")
    );
    assert!(harness.query_by_value(EDITED).is_none());

    let alpha = harness.get_by_label("alpha.txt").rect();
    drag(
        &mut harness,
        "beta.txt",
        alpha.left_center() + vec2(2.0, 0.0),
    );
    assert!(
        harness.get_by_label("beta.txt").rect().left()
            < harness.get_by_label("alpha.txt").rect().left()
    );
    harness.get_by_label("alpha.txt").click();
    harness.run();
    harness.get_by_value(EDITED).click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run();
    harness.get_by_value(ORIGINAL);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        ORIGINAL,
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/beta.txt")).unwrap(),
        "beta document\n"
    );
}

#[test]
fn resized_and_scaled_workspace_keeps_named_editor_controls_inside_pane() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    for (width, height, ppp) in [
        (1400.0, 880.0, 1.0),
        (620.0, 400.0, 1.0),
        (1400.0, 880.0, 2.0),
        (620.0, 400.0, 2.0),
    ] {
        harness
            .input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(ppp);
        harness.set_size(vec2(width, height));
        harness.run();
        harness.check_accessibility();
        let editor = harness.get_by_value(ORIGINAL).rect();
        let save = harness.get_by_label("保存").rect();
        // The actual emitted paint clip, not a duplicate layout calculation.
        let pane = harness
            .output()
            .shapes
            .iter()
            .map(|shape| shape.clip_rect)
            .filter(|clip| clip.contains(editor.center()) && clip.contains(save.center()))
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap_or_else(|| {
                let mut clips: Vec<_> = harness.output().shapes.iter().map(|shape| shape.clip_rect).collect();
                clips.dedup();
                panic!("editor and toolbar share no pane clip at {width}x{height}, ppp={ppp}: editor={editor:?}, save={save:?}, clips={clips:?}");
            });
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
        assert!(viewport.expand(1.0).contains_rect(pane));
        let scale_text: Vec<_> = harness
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| {
                if let egui::Shape::Text(text) = &clipped.shape
                    && text.galley.text().starts_with("界面 ")
                {
                    Some((clipped.clip_rect, text.visual_bounding_rect()))
                } else {
                    None
                }
            })
            .collect();
        assert!(!scale_text.is_empty(), "scale selector must remain visible");
        for (clip, text) in scale_text {
            assert!(
                clip.expand(1.0).contains_rect(text),
                "scale selector text is clipped at {width}x{height}, ppp={ppp}: text={text:?}, clip={clip:?}"
            );
        }
        assert!(
            pane.expand(1.0).contains_rect(editor),
            "document editor escapes pane at {width}x{height}, ppp={ppp}"
        );
        for label in ["保存", "查找"] {
            for control in harness.get_all_by_label(label) {
                let control = control.rect();
                assert!(
                    pane.expand(1.0).contains_rect(control),
                    "{label} escapes pane at {width}x{height}, ppp={ppp}: {control:?}, clip={pane:?}"
                );
            }
        }
        harness.get_by_value(ORIGINAL);
        capture(
            &mut harness,
            &format!("workspace-{width:.0}x{height:.0}-ppp{ppp}"),
        );
    }
    crate::workbench_ui_tests::set_interface_scale(&mut harness, "125%");
    harness.get_by_value(ORIGINAL);
    replace(&mut harness, ORIGINAL, EDITED);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        EDITED,
    );
}

#[test]
fn dragging_divider_resizes_visible_content_and_preserves_document_undo() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    replace(&mut harness, ORIGINAL, EDITED);
    let content_before = harness.get_by_value(EDITED).rect();
    let map_before = map_content_clip(&harness);
    // Hit the real splitter between the two painted content regions, not a tab.
    let start = egui::pos2(
        (map_before.right() + content_before.left()) * 0.5,
        content_before.center().y,
    );
    let destination = start - vec2(180.0, 0.0);
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(destination);
    harness.step();
    harness.drop_at(destination);
    harness.run();

    let content_after = harness.get_by_value(EDITED).rect();
    let map_after = map_content_clip(&harness);
    assert!(
        content_after.width() > content_before.width() + 100.0,
        "dragging the divider must widen the visible document: {content_before:?} -> {content_after:?}"
    );
    assert!(
        map_after.width() < map_before.width() - 100.0,
        "dragging the divider must shrink the visible map: {map_before:?} -> {map_after:?}"
    );
    assert!((content_after.right() - content_before.right()).abs() < 1.0);
    assert!((map_after.left() - map_before.left()).abs() < 1.0);
    harness.check_accessibility();
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.txt")).unwrap(),
        ORIGINAL
    );
    harness.get_by_value(EDITED).click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run();
    harness.get_by_value(ORIGINAL);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    harness.run();
    harness.get_by_value(EDITED);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        EDITED,
    );
    capture(&mut harness, "workspace-divider-dragged");
}

fn map_content_clip(harness: &Harness<'_, App>) -> Rect {
    let tab_bottom = harness.get_by_label("思维导图").rect().bottom();
    harness
        .output()
        .shapes
        .iter()
        .find_map(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text)
                if text.galley.text() == "workspace" && text.visual_bounding_rect().top() >= tab_bottom)
                .then_some(clipped.clip_rect)
        })
        .expect("the actual painted map content remains visible")
}

#[test]
fn fresh_and_transitioned_two_x_toolbar_render_identically() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    // Compare exact glyph geometry/coverage and readable pixels across DPI paths.
    let (_fresh_directory, mut fresh) = fixture_at(vec2(620.0, 400.0), 2.0);
    let (_transitioned_directory, mut transitioned) = fixture();
    transitioned.set_size(vec2(620.0, 400.0));
    transitioned.run();
    transitioned
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(2.0);
    transitioned.run();
    fresh.check_accessibility();
    transitioned.check_accessibility();
    capture(&mut fresh, "workspace-fresh-620x400-ppp2");
    capture(&mut transitioned, "workspace-transitioned-620x400-ppp2");
    let fresh_image = fresh.render().expect("render fresh 2x toolbar");
    let transitioned_image = transitioned
        .render()
        .expect("render transitioned 2x toolbar");
    let fresh_atlas = fresh.ctx.fonts_mut(|fonts| fonts.image());
    let transitioned_atlas = transitioned.ctx.fonts_mut(|fonts| fonts.image());
    for label in ["保存", "查找", "设置", "更多"] {
        let fresh_controls: Vec<_> = fresh.get_all_by_label(label).collect();
        let transitioned_controls: Vec<_> = transitioned.get_all_by_label(label).collect();
        assert_eq!(fresh_controls.len(), transitioned_controls.len());
        for (control, transitioned_control) in fresh_controls.iter().zip(&transitioned_controls) {
            let rect = control.rect();
            assert_eq!(
                rect,
                transitioned_control.rect(),
                "{label} layout changes after a DPI transition"
            );
            assert_exact_glyph_render(
                label,
                (painted_label(&fresh, label), &fresh_atlas, &fresh_image),
                (
                    painted_label(&transitioned, label),
                    &transitioned_atlas,
                    &transitioned_image,
                ),
                2.0,
            );
        }
    }
}

#[test]
fn workspace_toolbar_glyphs_match_isolated_editor_at_same_coordinates() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut workspace) = fixture_at(vec2(620.0, 400.0), 2.0);
    workspace.check_accessibility();
    let document = workspace.get_by_value(ORIGINAL).rect();
    let save = workspace.get_by_label("保存").rect();
    let pane = workspace
        .output()
        .shapes
        .iter()
        .map(|shape| shape.clip_rect)
        .filter(|clip| clip.contains(document.center()) && clip.contains(save.center()))
        .min_by(|a, b| a.area().total_cmp(&b.area()))
        .expect("the document and toolbar share their actual pane clip");
    let labels = ["已保存", "查找"];
    let glyphs: Vec<_> = labels
        .into_iter()
        .map(|label| (label, painted_label(&workspace, label).clone()))
        .collect();
    capture(&mut workspace, "workspace-glyph-regression");
    let workspace_image = workspace.render().expect("render the actual docked editor");
    let pixels_per_point = workspace.ctx.pixels_per_point();
    let workspace_atlas = workspace.ctx.fonts_mut(|fonts| fonts.image());
    // Keep only one live context, ruling out cross-context font texture ownership.
    drop(workspace);

    let mut editors = crate::editor::Editors::new();
    let notes = Notes::from_file(directory.path().join("isolated-notes.json"));
    let path = directory.path().join("workspace/alpha.txt");
    let mut isolated = Harness::builder()
        .with_size(vec2(620.0, 400.0))
        .with_pixels_per_point(2.0)
        .with_context_setup(|ctx| {
            crate::fonts::install(ctx);
            crate::workbench_style::install(ctx, crate::settings::StyleSel::default());
        })
        .build_ui(move |ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                ui.set_clip_rect(pane);
                editors.ui(
                    ui,
                    1,
                    &path,
                    crate::editor::DocumentKind::File,
                    &notes,
                    Default::default(),
                );
            });
        });
    isolated.run();
    isolated.check_accessibility();
    isolated.get_by_value(ORIGINAL);
    capture(&mut isolated, "isolated-editor-glyph-reference");
    let reference = isolated.render().expect("render the same isolated editor");
    assert_eq!(pixels_per_point, isolated.ctx.pixels_per_point());
    let reference_atlas = isolated.ctx.fonts_mut(|fonts| fonts.image());
    let mut relocated_glyphs = 0;
    for (label, text) in glyphs {
        relocated_glyphs += assert_exact_glyph_render(
            label,
            (&text, &workspace_atlas, &workspace_image),
            (
                painted_label(&isolated, label),
                &reference_atlas,
                &reference,
            ),
            pixels_per_point,
        );
    }
    eprintln!(
        "exact physical meshes and coverage match; {relocated_glyphs} glyphs use different atlas addresses"
    );
}

/// Compare physical ink geometry and exact atlas coverage, not atlas addresses.
fn assert_exact_glyph_render(
    label: &str,
    actual: (
        &egui::epaint::TextShape,
        &egui::ColorImage,
        &image::RgbaImage,
    ),
    expected: (
        &egui::epaint::TextShape,
        &egui::ColorImage,
        &image::RgbaImage,
    ),
    pixels_per_point: f32,
) -> usize {
    let (text, workspace_atlas, workspace_image) = actual;
    let (reference_text, reference_atlas, reference) = expected;
    let mut relocated_glyphs = 0;
    let rect = text.visual_bounding_rect();
    assert_eq!(rect, reference_text.visual_bounding_rect());
    assert_eq!(text.pos, reference_text.pos, "{label} origin differs");
    assert_eq!(text.angle, reference_text.angle, "{label} rotation differs");
    assert_eq!(text.galley.rows.len(), reference_text.galley.rows.len());
    for (row, baseline) in text.galley.rows.iter().zip(&reference_text.galley.rows) {
        assert_eq!(row.pos, baseline.pos, "{label} row origin differs");
        assert_eq!(row.size, baseline.size, "{label} row size differs");
        assert_eq!(row.glyphs.len(), baseline.glyphs.len());
        assert_eq!(row.visuals.mesh.indices, baseline.visuals.mesh.indices);
        assert_eq!(
            row.visuals.mesh.vertices.len(),
            baseline.visuals.mesh.vertices.len()
        );
        for (vertex, expected) in row
            .visuals
            .mesh
            .vertices
            .iter()
            .zip(&baseline.visuals.mesh.vertices)
        {
            assert_eq!(
                (
                    (text.pos.to_vec2() + row.pos.to_vec2() + vertex.pos.to_vec2())
                        * pixels_per_point,
                    vertex.color,
                ),
                (
                    (reference_text.pos.to_vec2()
                        + baseline.pos.to_vec2()
                        + expected.pos.to_vec2())
                        * pixels_per_point,
                    expected.color,
                ),
                "{label} physical glyph mesh differs"
            );
        }
        for (glyph, expected) in row.glyphs.iter().zip(&baseline.glyphs) {
            let actual_uv = glyph.uv_rect;
            let expected_uv = expected.uv_rect;
            relocated_glyphs += usize::from(actual_uv.min != expected_uv.min);
            let dimensions =
                |uv: egui::epaint::text::UvRect| [uv.max[0] - uv.min[0], uv.max[1] - uv.min[1]];
            let size = dimensions(actual_uv);
            assert_eq!(
                size,
                dimensions(expected_uv),
                "{label} glyph bitmap size differs"
            );
            let mut actual_glyph = *glyph;
            let mut expected_glyph = *expected;
            actual_glyph.uv_rect.min = [0, 0];
            actual_glyph.uv_rect.max = size;
            expected_glyph.uv_rect.min = [0, 0];
            expected_glyph.uv_rect.max = size;
            assert_eq!(
                actual_glyph, expected_glyph,
                "{label} glyph geometry differs"
            );
            for y in 0..usize::from(size[1]) {
                for x in 0..usize::from(size[0]) {
                    assert_eq!(
                        workspace_atlas[(
                            usize::from(actual_uv.min[0]) + x,
                            usize::from(actual_uv.min[1]) + y,
                        )],
                        reference_atlas[(
                            usize::from(expected_uv.min[0]) + x,
                            usize::from(expected_uv.min[1]) + y,
                        )],
                        "{label} glyph {:?} coverage differs at texel ({x}, {y})",
                        glyph.chr
                    );
                }
            }
        }
    }
    assert_eq!(
        text.galley.job.sections, reference_text.galley.job.sections,
        "{label} text formatting differs in the docked editor"
    );
    assert_eq!(
        (
            text.fallback_color,
            text.override_text_color,
            text.opacity_factor,
            text.underline,
        ),
        (
            reference_text.fallback_color,
            reference_text.override_text_color,
            reference_text.opacity_factor,
            reference_text.underline,
        ),
        "{label} text paint differs in the docked editor"
    );
    let min = (rect.min.to_vec2() * pixels_per_point).floor();
    let max = (rect.max.to_vec2() * pixels_per_point).ceil();
    // Separate atlas allocations can round filtered RGB by one GPU byte.
    // Exact physical meshes and atlas coverage above are the glyph contract;
    // each actual frame must also show readable ink and real negative space.
    let background = reference.get_pixel(min.x as u32 - 2, min.y as u32);
    assert_eq!(
        workspace_image.get_pixel(min.x as u32 - 2, min.y as u32),
        background,
        "{label} actual painted backgrounds differ"
    );
    let luminance = |pixel: &image::Rgba<u8>| {
        let linear = |channel: u8| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(pixel[0]) + 0.7152 * linear(pixel[1]) + 0.0722 * linear(pixel[2])
    };
    let background_luminance = luminance(background);
    for (name, frame) in [("workspace", &workspace_image), ("isolated", &reference)] {
        let mut has_background = false;
        let mut strongest_contrast = 1.0_f32;
        for y in min.y as u32..max.y as u32 {
            for x in min.x as u32..max.x as u32 {
                let pixel = frame.get_pixel(x, y);
                assert_eq!(pixel[3], 255, "{name} {label} surface must be opaque");
                has_background |= pixel == background;
                let ink = luminance(pixel);
                let contrast =
                    (ink.max(background_luminance) + 0.05) / (ink.min(background_luminance) + 0.05);
                strongest_contrast = strongest_contrast.max(contrast);
            }
        }
        assert!(has_background, "{name} {label} has no negative space");
        assert!(
            strongest_contrast >= 4.5,
            "{name} {label} has no readable ink: {strongest_contrast}:1"
        );
    }
    relocated_glyphs
}

fn painted_label<'h, State>(
    harness: &'h Harness<'_, State>,
    label: &str,
) -> &'h egui::epaint::TextShape {
    harness
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text),
            _ => None,
        })
        .expect("the label must be actually painted")
}

pub(super) fn painted_filename(harness: &Harness<'_, App>, name: &str) -> Rect {
    let tab = harness.get_by_label(name).rect();
    harness
        .output()
        .shapes
        .iter()
        .find_map(|clipped| {
            if let egui::Shape::Text(text) = &clipped.shape
                && text.galley.text() == name
            {
                let rect = Rect::from_min_size(text.pos, text.galley.size());
                if !tab.intersects(rect) && clipped.clip_rect.contains_rect(rect) {
                    return Some(rect);
                }
            }
            None
        })
        .expect("filename is fully readable in the painted map with editor open")
}

#[test]
fn preview_open_and_close_returns_to_readable_map_without_losing_document() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    crate::session_ui_tests::open_file(&mut harness, "beta.txt", "beta document\n");
    replace(&mut harness, "beta document\n", "unsaved beta document\n");
    harness.get_by_label("alpha.txt").click();
    harness.run();
    replace(&mut harness, ORIGINAL, EDITED);
    // Space in the editor remains text input, not a preview shortcut.
    harness.key_press(Key::End);
    harness.event(egui::Event::Text(" ".into()));
    harness.key_press(Key::Space);
    harness.run();
    assert!(harness.query_by_label("预览").is_none());
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run();
    harness.get_by_value(EDITED);

    crate::workbench_ui_tests::select_map_file(&mut harness, "alpha.txt");
    let full_map = map_content_clip(&harness);
    assert!(
        painted_filename(&harness, "alpha.txt").height() >= 10.0,
        "map filename remains readable at normal size"
    );
    for close in [Some(Key::Space), None, Some(Key::Escape)] {
        harness.key_press(Key::Space);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            harness.step();
            if harness
                .query_by_value(ORIGINAL.trim_end_matches('\n'))
                .is_some()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "preview must finish loading the actual file contents"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        harness.run();
        harness.get_by_label("预览");
        harness.get_by_label("关闭预览");
        let docked_map = map_content_clip(&harness);
        assert!(
            docked_map.width() < full_map.width() - 100.0,
            "opening a docked preview must reserve visible width"
        );
        assert!(
            (docked_map.width() - full_map.width() * (2.0 / 3.0)).abs() < 3.0,
            "preview must reopen with two thirds of the main region reserved for the map"
        );
        if close == Some(Key::Space) {
            capture(&mut harness, "preview-open-docked");
        }
        harness.get_by_value(EDITED);
        if let Some(key) = close {
            harness.key_press(key);
        } else {
            harness.get_by_label("关闭预览").click();
        }
        harness.run();
        assert!(harness.query_by_label("预览").is_none());
        assert!(harness.query_by_label("关闭预览").is_none());
        assert!(harness.query_by_label("选中节点后按空格预览").is_none());
        let reclaimed = map_content_clip(&harness);
        assert!((reclaimed.min - full_map.min).length() < 1.0);
        assert!((reclaimed.size() - full_map.size()).length() < 1.0);
        assert!(
            reclaimed.width() > docked_map.width() + 100.0,
            "closing the preview must reclaim its docked width"
        );
        if close == Some(Key::Space) {
            capture(&mut harness, "preview-closed-reclaimed");
        }
        painted_filename(&harness, "alpha.txt");
        harness.get_by_value(EDITED);
        harness.get_by_label("beta.txt");
        assert_eq!(
            std::fs::read_to_string(directory.path().join("workspace/beta.txt")).unwrap(),
            "beta document\n"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join("workspace/alpha.txt")).unwrap(),
            ORIGINAL
        );
    }
    harness.get_by_value(EDITED).click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run();
    harness.get_by_value(ORIGINAL);
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    harness.run();
    harness.get_by_value(EDITED);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        EDITED,
    );
    harness.get_by_label("beta.txt").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("unsaved beta document\n")
    );
    save(
        &mut harness,
        &directory.path().join("workspace/beta.txt"),
        "unsaved beta document\n",
    );
}

#[test]
fn second_app_restores_user_split_sizes_tab_order_and_editable_documents() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut first) = fixture();
    let root = directory.path().join("workspace");
    first.state_mut().pending_file = Some(root.join("beta.txt"));
    first.run();
    let alpha = first.get_by_label("alpha.txt").rect();
    drag(&mut first, "beta.txt", alpha.left_center() + vec2(2.0, 0.0));
    first.get_by_label("alpha.txt").click();
    first.run();
    replace(&mut first, ORIGINAL, EDITED);
    save(&mut first, &root.join("alpha.txt"), EDITED);

    // Resize the actual divider, then split Preview beneath Map by a real drag.
    let content = first.get_by_value(EDITED).rect();
    let map = map_content_clip(&first);
    let divider = egui::pos2((map.right() + content.left()) * 0.5, content.center().y);
    first.hover_at(divider);
    first.step();
    first.drag_at(divider);
    first.step();
    first.hover_at(divider - vec2(160.0, 0.0));
    first.step();
    first.drop_at(divider - vec2(160.0, 0.0));
    first.run();
    assert!(first.get_by_value(EDITED).rect().width() > content.width() + 100.0);
    crate::workbench_ui_tests::select_map_file(&mut first, "alpha.txt");
    first.key_press(Key::Space);
    first.run();
    first.get_by_label("关闭预览");
    let map = map_content_clip(&first);
    drag(
        &mut first,
        "预览",
        egui::pos2(map.center().x, map.bottom() - 12.0),
    );
    assert!(
        first.get_by_label("预览").rect().top()
            > first.get_by_label("思维导图").rect().bottom() + 20.0
    );
    assert!(
        first.get_by_label("beta.txt").rect().left()
            < first
                .get_by_role_and_label(egui::Role::Button, "alpha.txt")
                .rect()
                .left()
    );
    first.get_by_value(EDITED);
    assert!(first.query_by_value("beta document\n").is_none());
    let labels = ["思维导图", "beta.txt", "alpha.txt"];
    let tabs_before = labels.map(|label| {
        first
            .get_by_role_and_label(egui::Role::Button, label)
            .rect()
    });
    let document_before = first.get_by_value(EDITED).rect();
    let state_file = directory.path().join("saved-workspace.json");
    std::fs::write(
        &state_file,
        serde_json::to_vec(&first.state().workspace.as_ref().unwrap().snapshot()).unwrap(),
    )
    .unwrap();
    drop(first);

    let state: crate::workspace::WorkspaceState =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    let notes_file = directory.path().join("notes.json");
    let restored_root = root.clone();
    let mut second = Harness::builder()
        .with_size(vec2(1400.0, 880.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = App::new(restored_root.clone());
            app.workspace = Some(crate::workspace::Workspace::restore(state));
            app.notes = Notes::from_file(notes_file);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    second.run();
    assert!(second.query_by_label("预览").is_none());
    assert!(second.query_by_label("选中节点后按空格预览").is_none());
    for (label, expected) in labels.into_iter().zip(tabs_before) {
        let actual = second
            .get_by_role_and_label(egui::Role::Button, label)
            .rect();
        assert!(
            (actual.min - expected.min).length() < 1.0,
            "{label}: {expected:?} -> {actual:?}"
        );
        assert!(
            (actual.size() - expected.size()).length() < 1.0,
            "{label}: {expected:?} -> {actual:?}"
        );
    }
    let restored_document = second.get_by_value(EDITED).rect();
    assert!((restored_document.min - document_before.min).length() < 1.0);
    assert!((restored_document.size() - document_before.size()).length() < 1.0);
    assert!(second.query_by_value("beta document\n").is_none());
    replace(
        &mut second,
        EDITED,
        "edited after restoring\nstill independent\n",
    );
    save(
        &mut second,
        &root.join("alpha.txt"),
        "edited after restoring\nstill independent\n",
    );
    second.get_by_label("beta.txt").click();
    second.run();
    assert_eq!(
        second
            .get_by_label("文档内容")
            .accesskit_node()
            .value()
            .as_deref(),
        Some("beta document\n")
    );
    std::fs::write(root.join("gamma.txt"), "third document\nnew editor\n").unwrap();
    second.state_mut().pending_file = Some(root.join("gamma.txt"));
    second.run();
    replace(
        &mut second,
        "third document\nnew editor\n",
        "third edited independently\nnew editor\n",
    );
    save(
        &mut second,
        &root.join("gamma.txt"),
        "third edited independently\nnew editor\n",
    );
    second.get_by_label("alpha.txt").click();
    second.run();
    second.get_by_value("edited after restoring\nstill independent\n");
    assert_eq!(
        std::fs::read_to_string(root.join("beta.txt")).unwrap(),
        "beta document\n"
    );
    second.check_accessibility();
}

fn restored_identity_allows_independent_documents(
    largest_editor: Option<u64>,
    largest_tile: Option<u64>,
) {
    use crate::{
        navigation_ui_tests::{has_document, wait_until},
        workspace::{Workspace, WorkspaceState},
    };

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir_all(root.join("left")).unwrap();
    std::fs::create_dir(root.join("right")).unwrap();
    let documents = [
        (
            "left/shared.txt",
            "left original\nsource document\n",
            "left saved independently\nsource document\n",
        ),
        (
            "right/shared.txt",
            "right original\nsource document\n",
            "right saved independently\nsource document\n",
        ),
        (
            "gamma.txt",
            "gamma original\nnew document\n",
            "gamma saved independently\nnew document\n",
        ),
        (
            "delta.txt",
            "delta original\nnew document\n",
            "delta saved independently\nnew document\n",
        ),
    ];
    for (path, original, _) in documents {
        std::fs::write(root.join(path), original).unwrap();
    }
    let tile = |id: u64| largest_tile.map_or(id, |max| max - 7 + id);
    let editor = |id: u64| largest_editor.map_or(id, |max| max - 2 + id);
    let mut saved = serde_json::to_value(Workspace::default().snapshot()).unwrap();
    saved["tree"]["root"] = tile(7).into();
    saved["tree"]["tiles"] = serde_json::json!({
        "next_tile_id": largest_tile.unwrap_or(u64::MAX - 1),
        "invisible": [tile(2)],
        "tiles": {
            tile(1).to_string(): {"Pane": "Map"},
            tile(2).to_string(): {"Pane": "Preview"},
            tile(3).to_string(): {"Container": {"Tabs": {
                "children": [tile(1), tile(2)], "active": tile(1)
            }}},
            tile(4).to_string(): {"Pane": {"Editor": {
                "id": editor(1), "path": root.join("left/shared.txt"), "kind": "File"
            }}},
            tile(5).to_string(): {"Pane": {"Editor": {
                "id": editor(2), "path": root.join("right/shared.txt"), "kind": "File"
            }}},
            tile(6).to_string(): {"Container": {"Tabs": {
                "children": [tile(4), tile(5)], "active": tile(5)
            }}},
            tile(7).to_string(): {"Container": {"Linear": {
                "children": [tile(3), tile(6)], "dir": "Horizontal",
                "shares": {"shares": {tile(3).to_string(): 0.6, tile(6).to_string(): 1.4}}
            }}}
        }
    });
    if largest_tile.is_some() {
        // Grid holes are positional; replacing identities must not pack them.
        saved["tree"]["tiles"]["tiles"][tile(7).to_string()]["Container"] = serde_json::json!({"Grid": {
            "children": [tile(3), null, tile(6)], "layout": {"Columns": 2},
            "col_shares": [1.3, 0.7], "row_shares": [0.4, 0.6]
        }});
    }
    let state_file = directory.path().join("workspace.json");
    std::fs::write(&state_file, serde_json::to_vec(&saved).unwrap()).unwrap();

    let launch = || {
        let state: WorkspaceState =
            serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
        let restored_root = root.clone();
        let notes_file = directory.path().join("notes.json");
        let mut harness = Harness::builder()
            .with_size(vec2(1400.0, 880.0))
            .with_context_setup(crate::fonts::install)
            .build_eframe(move |_| {
                let mut app = App::new(restored_root);
                app.workspace = Some(Workspace::restore(state));
                app.notes = Notes::from_file(notes_file);
                app.watch_on = false;
                app.watcher = None;
                app
            });
        harness.run();
        harness
    };
    let mut first = launch();
    first.get_by_value(documents[1].1);
    assert!(first.query_by_label("预览").is_none());
    let original_document = first.get_by_value(documents[1].1).rect();
    let original_tabs = ["思维导图", "left/shared.txt", "right/shared.txt"]
        .map(|label| first.get_by_label(label).rect());
    assert!(original_tabs[1].left() < original_tabs[2].left());

    for (path, original, edited) in &documents[2..] {
        first.key_press_modifiers(Modifiers::COMMAND, Key::P);
        first.step();
        first.event(egui::Event::Text((*path).to_owned()));
        wait_until(&mut first, "new document result", |harness| {
            harness
                .query_by_role_and_label(egui::Role::Button, path)
                .is_some()
        });
        first.key_press(Key::Enter);
        wait_until(&mut first, "new document", |harness| {
            harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, original)
        });
        replace(&mut first, original, edited);
        save(&mut first, &root.join(path), edited);
    }
    for (path, original, edited) in &documents[..2] {
        first.get_by_label(path).click();
        first.run();
        replace(&mut first, original, edited);
        save(&mut first, &root.join(path), edited);
    }
    std::fs::write(
        &state_file,
        serde_json::to_vec(&first.state().workspace.as_ref().unwrap().snapshot()).unwrap(),
    )
    .unwrap();
    drop(first);

    let mut second = launch();
    second.get_by_value(documents[1].2);
    assert!(second.query_by_label("预览").is_none());
    let restored_document = second.get_by_value(documents[1].2).rect();
    assert!((restored_document.min - original_document.min).length() < 1.0);
    assert!((restored_document.size() - original_document.size()).length() < 1.0);
    for (label, expected) in ["思维导图", "left/shared.txt", "right/shared.txt"]
        .into_iter()
        .zip(original_tabs)
    {
        let actual = second.get_by_label(label).rect();
        assert!((actual.min - expected.min).length() < 1.0, "{label}");
        assert!((actual.size() - expected.size()).length() < 1.0, "{label}");
    }
    for (path, _, edited) in documents {
        second.get_by_label(path).click();
        second.run();
        second.get_by_value(edited);
        assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), edited);
    }
    replace(
        &mut second,
        documents[3].2,
        "delta editable after relaunch\nnew document\n",
    );
    save(
        &mut second,
        &root.join("delta.txt"),
        "delta editable after relaunch\nnew document\n",
    );
    second.check_accessibility();
}

#[test]
fn near_maximum_editor_identities_restore_edit_and_relaunch() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    restored_identity_allows_independent_documents(Some(u64::MAX - 2), None);
}

#[test]
fn near_maximum_tile_identities_restore_edit_and_relaunch() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    restored_identity_allows_independent_documents(None, Some(u64::MAX - 2));
}

#[test]
fn maximum_editor_and_tile_identities_restore_edit_and_relaunch() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    restored_identity_allows_independent_documents(Some(u64::MAX), Some(u64::MAX));
}

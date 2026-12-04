//! End-to-end dock interactions against the real eframe application.
use std::path::Path;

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
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let notes_file = directory.path().join("notes.json");
    std::fs::write(root.join("alpha.txt"), ORIGINAL).unwrap();
    std::fs::write(root.join("beta.txt"), "beta document\n").unwrap();
    let mut harness = Harness::builder()
        .with_size(vec2(1400.0, 880.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = App::new(root.clone());
            app.pending_file = Some(root.join("alpha.txt"));
            app.notes = Notes::from_file(notes_file);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    if std::env::var_os("FMM_UI_CAPTURE_DIR").is_some() {
        // Exercise texture uploads frame-by-frame, as the native renderer does,
        // including font-atlas changes when moving between DPI scales.
        harness.set_render_every_step(true);
    }
    harness.run();
    (directory, harness)
}

fn replace(harness: &mut Harness<'_, App>, old: &str, new: &str) {
    harness.get_by_value(old).click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(new.to_owned()));
    harness.run();
    harness.get_by_value(new);
}

fn drag(harness: &mut Harness<'_, App>, label: &str, destination: Pos2) {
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

fn capture(harness: &mut Harness<'_, App>, name: &str) {
    if let Some(directory) = std::env::var_os("FMM_UI_CAPTURE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        harness
            .render()
            .expect("render actual workspace")
            .save(directory.join(format!("{name}.png")))
            .unwrap();
    }
}

#[test]
fn dragging_document_between_panes_preserves_unsaved_content() {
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
    assert!(moved.left() < harness.get_by_label("预览").rect().left());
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
    let (directory, mut harness) = fixture();
    for (width, height, ppp) in [
        (1400.0, 880.0, 1.0),
        (620.0, 400.0, 1.0),
        (1400.0, 880.0, 2.0),
        (620.0, 400.0, 2.0),
    ] {
        harness.set_pixels_per_point(ppp);
        harness.run();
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
        for label in ["保存", "自动换行", "字号", "查找"] {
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
    harness.get_by_label("界面缩放").click();
    harness.run();
    harness.get_by_label("125%").click();
    harness.run();
    harness.get_by_value(ORIGINAL);
    replace(&mut harness, ORIGINAL, EDITED);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        EDITED,
    );
}

fn painted_filename(harness: &Harness<'_, App>, name: &str) -> Rect {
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
    let (directory, mut harness) = fixture();
    let filename = painted_filename(&harness, "alpha.txt");
    assert!(
        filename.height() >= 10.0,
        "map filename remains readable at normal size"
    );
    let position = filename.center();
    harness.hover_at(position);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    harness.run();
    harness.key_press(Key::Space);
    harness.run();
    harness.get_by_label("空格关闭内容");
    harness.get_by_label("关闭预览").click();
    harness.run();
    painted_filename(&harness, "alpha.txt");
    harness.get_by_value(ORIGINAL);
    replace(&mut harness, ORIGINAL, EDITED);
    save(
        &mut harness,
        &directory.path().join("workspace/alpha.txt"),
        EDITED,
    );
}

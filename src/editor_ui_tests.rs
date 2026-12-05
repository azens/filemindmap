use std::path::Path;
use std::time::Duration;

use eframe::egui::{self, Key, Modifiers};
use egui_kittest::{Harness, kittest::Queryable};

fn file_app(root: &Path, path: &Path) -> Harness<'static, crate::App> {
    let root = root.to_owned();
    let path = path.to_owned();
    let mut harness = Harness::new_eframe(move |cc| {
        crate::fonts::install(&cc.egui_ctx);
        let mut app = crate::App::new(root.clone());
        app.notes = crate::notes::Notes::from_file(root.parent().unwrap().join("notes.json"));
        app.watch_on = false;
        app.watcher = None;
        app.selected = Some(path.clone());
        app.pending_file = Some(path);
        app
    });
    harness.set_size(egui::vec2(1000.0, 720.0));
    harness.run();
    harness
}

fn replace_buffer(harness: &mut Harness<'_, crate::App>, text: &str) {
    harness.get_by_label("文档内容").click();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run();
    harness.event(egui::Event::Text(text.to_owned()));
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some(text)
    );
}

fn capture(harness: &mut Harness<'_, crate::App>, name: &str) {
    if let Some(directory) = std::env::var_os("FMM_UI_CAPTURE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{name}.png"));
        harness.render().unwrap().save(&path).unwrap();
        eprintln!("editor UI capture: {}", path.display());
    }
}

fn assert_editor_theme(
    harness: &mut Harness<'_, crate::App>,
    text: &str,
    dark: bool,
) -> Vec<egui::Color32> {
    fn luminance(rgb: [u8; 3]) -> f32 {
        let linear = |channel: u8| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
    }
    fn contrast(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    let document = harness.get_by_label("文档内容").rect();
    let tab = harness.get_by_label("sample.rs").rect();
    let code = painted_text(harness)
        .into_iter()
        .find(|shape| shape.galley.text() == text)
        .expect("the dirty source must actually be painted");
    let glyphs = code.visual_bounding_rect().intersect(document);
    let tokens: Vec<_> = code
        .galley
        .job
        .sections
        .iter()
        .filter(|section| {
            !text[section.byte_range.start.0..section.byte_range.end.0]
                .trim()
                .is_empty()
        })
        .map(|section| {
            (
                &text[section.byte_range.start.0..section.byte_range.end.0],
                section.format.color,
            )
        })
        .collect();
    let pixels_per_point = harness.ctx.pixels_per_point();
    let image = harness.render().expect("render actual editor theme");
    let sample = |position: egui::Pos2| {
        *image.get_pixel(
            (position.x * pixels_per_point) as u32,
            (position.y * pixels_per_point) as u32,
        )
    };
    // These surfaces are painted by the actual editor/tab, not composited over
    // an invented headless background: transparent black must fail this check.
    let background = sample(document.right_bottom() - egui::vec2(16.0, 16.0));
    for (surface, pixel) in [
        ("editor", background),
        (
            "active tab",
            sample(tab.center_top() + egui::vec2(0.0, 3.0)),
        ),
    ] {
        assert_eq!(pixel[3], 255, "{surface} must paint its background");
        let brightness = luminance([pixel[0], pixel[1], pixel[2]]);
        assert!(
            if dark {
                brightness < 0.08
            } else {
                brightness > 0.7
            },
            "{surface} has the wrong visible theme: {pixel:?}"
        );
    }
    let background = luminance([background[0], background[1], background[2]]);
    let minimum = tokens
        .iter()
        .map(|(_, color)| contrast(background, luminance([color.r(), color.g(), color.b()])))
        .fold(f32::INFINITY, f32::min);
    eprintln!("editor dark={dark}: minimum syntax contrast {minimum:.5}:1");
    assert!(
        tokens.windows(2).any(|pair| pair[0].1 != pair[1].1),
        "readable source must retain distinct syntax colors"
    );
    for (token, color) in &tokens {
        let ratio = contrast(background, luminance([color.r(), color.g(), color.b()]));
        assert!(
            ratio >= 4.5,
            "painted syntax token {token:?} is illegible: {ratio:.2}:1 against the editor"
        );
    }
    let min = (glyphs.min.to_vec2() * pixels_per_point).floor();
    let max = (glyphs.max.to_vec2() * pixels_per_point).ceil();
    let strongest_glyph_contrast = (min.y as u32..max.y as u32)
        .flat_map(|y| (min.x as u32..max.x as u32).map(move |x| (x, y)))
        .map(|(x, y)| {
            let pixel = image.get_pixel(x, y);
            assert_eq!(
                pixel[3], 255,
                "source must paint onto its actual editor surface"
            );
            contrast(background, luminance([pixel[0], pixel[1], pixel[2]]))
        })
        .fold(1.0_f32, f32::max);
    assert!(
        strongest_glyph_contrast >= 4.5,
        "rasterized source must contain readable glyph strokes: {strongest_glyph_contrast}"
    );
    tokens.into_iter().map(|(_, color)| color).collect()
}

#[test]
fn switching_editor_themes_repaints_source_and_tabs_without_losing_draft_focus_or_undo() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("sample.rs");
    let original = "fn original() {}\n";
    let draft = "fn main() {\n    println!(\"retained draft\");\n}\n";
    std::fs::write(&path, original).unwrap();
    let mut harness = file_app(&root, &path);
    replace_buffer(&mut harness, draft);
    let mut previous = None;
    for (index, (choice, system_theme, dark)) in [
        ("亮色", egui::Theme::Dark, false),
        ("暗色", egui::Theme::Light, true),
        ("系统", egui::Theme::Light, false),
        ("系统", egui::Theme::Dark, true),
    ]
    .into_iter()
    .enumerate()
    {
        harness.input_mut().system_theme = Some(system_theme);
        harness.get_by_label("设置").click();
        harness.run();
        harness.get_by_label(choice).click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        harness.get_by_label("未保存");
        assert_eq!(
            harness.get_by_label("文档内容").value().as_deref(),
            Some(draft)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        capture(&mut harness, &format!("editor-theme-{index}-{choice}"));
        let colors = assert_editor_theme(&mut harness, draft, dark);
        if let Some(previous) = &previous {
            assert_ne!(
                *previous, colors,
                "syntax colors must follow the visible theme"
            );
        }
        previous = Some(colors);
    }
    // No click back into the source: settings must restore its keyboard focus
    // and switching the theme must retain the existing document undo history.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some(original)
    );
    harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some(draft)
    );
    harness.event(egui::Event::Text("// still focused\n".into()));
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{draft}// still focused\n")
    );
}

#[test]
fn file_formats_save_exact_utf8_only_on_command_s() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    for (extension, edited) in [
        ("md", "# 标题 🦀\n\n**café** 与 `code`\n"),
        ("txt", "plain 中文\nnaïve 👩‍💻\n"),
        ("rs", "fn main() {\n    println!(\"你好 🦀\");\n}\n"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let path = root.join(format!("sample.{extension}"));
        std::fs::write(&path, "original\n").unwrap();
        let mut harness = file_app(&root, &path);
        replace_buffer(&mut harness, edited);
        if extension == "rs" {
            let code = painted_text(&harness)
                .into_iter()
                .find(|shape| shape.galley.job.text == edited)
                .expect("Rust buffer must be painted, not only present in accessibility state");
            let colors: std::collections::HashSet<_> = code
                .galley
                .job
                .sections
                .iter()
                .map(|section| section.format.color)
                .collect();
            assert!(
                colors.len() > 1,
                "Rust tokens must render in distinct syntax colors"
            );
            assert!(code.override_text_color.is_none());
        }
        harness.get_by_label("未保存");
        // File buffers must remain unsaved even after the note autosave deadline.
        std::thread::sleep(Duration::from_millis(550));
        harness.run();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
        capture(&mut harness, &format!("editor-{extension}"));
        harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
        harness.run();
        assert_eq!(std::fs::read(&path).unwrap(), edited.as_bytes());
        harness.get_by_label("已保存");
    }
}

#[test]
fn dirty_file_close_cancel_discard_and_save_preserve_the_chosen_content() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("close.md");
    std::fs::write(&path, "original\n").unwrap();
    let mut harness = file_app(&root, &path);
    replace_buffer(&mut harness, "尚未保存 🦀\n");

    harness.key_press(Key::Escape);
    harness.run();
    harness.get_by_label("文件有未保存的更改");
    harness.get_by_label("取消").click();
    harness.run();
    assert!(harness.query_by_label("文件有未保存的更改").is_none());
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("尚未保存 🦀\n")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");

    harness.get_by_label("文档内容").focus();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.run();
    harness.key_press(Key::Escape);
    harness.run();
    harness.get_by_label("放弃更改").click();
    harness.run();
    assert!(harness.query_by_label("文档内容").is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");

    harness.get_by_label("更多").click();
    harness.run();
    harness.get_by_label("编辑文件").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("original\n")
    );
    replace_buffer(&mut harness, "最终保存 café\n");
    harness.key_press(Key::Escape);
    harness.run();
    capture(&mut harness, "editor-dirty-close");
    harness.get_by_label("保存并关闭").click();
    harness.run();
    assert!(harness.query_by_label("文档内容").is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "最终保存 café\n");
}

#[test]
fn unicode_search_selection_replace_and_save_from_replace_field() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("unicode.txt");
    std::fs::write(&path, "前🙂猫 café 猫尾\n").unwrap();
    let mut harness = file_app(&root, &path);
    harness.set_size(egui::vec2(700.0, 720.0));
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.run();
    harness.get_by_label("查找（区分大小写）").type_text("猫");
    harness.run();
    harness.get_by_label("下一个").click();
    harness.run();
    harness.event(egui::Event::Text("犬".to_owned()));
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("前🙂犬 café 猫尾\n")
    );
    harness.get_by_label("下一个").click();
    harness.run();
    harness.event(egui::Event::Text("猫咪".to_owned()));
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("前🙂犬 café 猫咪尾\n")
    );
    harness.get_by_label("替换").click();
    harness.run();
    harness.get_by_label("替换为").click();
    harness.run();
    harness.get_by_label("替换为").type_text("鳥🦜");
    harness.run();
    harness.get_by_label("全部替换").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("前🙂犬 café 鳥🦜咪尾\n")
    );
    let editor = harness.get_by_label("文档内容").rect();
    for label in [
        "保存",
        "查找",
        "查找（区分大小写）",
        "下一个",
        "替换",
        "替换为",
        "全部替换",
    ] {
        let control = harness.get_by_label(label).rect();
        assert!(
            control.min.x >= editor.min.x - 8.0,
            "{label} leaves its pane"
        );
        assert!(
            control.max.x <= editor.max.x + 8.0,
            "{label} leaves its pane"
        );
        assert!(
            control.max.y <= editor.min.y,
            "{label} overlaps document text"
        );
    }
    capture(&mut harness, "editor-unicode-replace");
    harness.get_by_label("替换为").focus();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "前🙂犬 café 鳥🦜咪尾\n"
    );
}

#[test]
fn offscreen_utf8_search_scrolls_to_visible_selection_and_saves() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("long.txt");
    let prefix = "普通行 café 🦀\n".repeat(150);
    let text = format!("{prefix}唯一命中猫尾\n{}", "后续行\n".repeat(30));
    std::fs::write(&path, &text).unwrap();
    let mut harness = file_app(&root, &path);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.run();
    harness
        .get_by_label("查找（区分大小写）")
        .type_text("唯一命中猫");
    harness.run();
    harness.get_by_label("下一个").click();
    harness.run();

    let hit_index = prefix.chars().count();
    let mut selection_painted = false;
    for shape in &harness.output().shapes {
        if let egui::Shape::Text(painted) = &shape.shape
            && painted.galley.job.text == text
        {
            let start = painted
                .galley
                .pos_from_cursor(egui::text::CCursor::new(hit_index));
            let end = painted
                .galley
                .pos_from_cursor(egui::text::CCursor::new(hit_index + 5));
            let rect = start.union(end).translate(painted.pos.to_vec2());
            assert!(
                shape.clip_rect.contains_rect(rect),
                "search hit must be visibly inside the editor viewport"
            );
            // egui paints selection as a solid quad in the text row's mesh.
            selection_painted = painted.galley.rows.iter().any(|row| {
                row.visuals
                    .mesh
                    .vertices
                    .iter()
                    .filter(|vertex| {
                        vertex.uv == egui::epaint::WHITE_UV
                            && vertex.color.a() > 0
                            && rect
                                .expand(0.5)
                                .contains(vertex.pos + row.pos.to_vec2() + painted.pos.to_vec2())
                    })
                    .count()
                    == 4
            });
        }
    }
    assert!(
        selection_painted,
        "the visible search hit must have a painted selection"
    );
    capture(&mut harness, "editor-offscreen-search");
    harness.event(egui::Event::Text("替换完成🦀".to_owned()));
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        text.replacen("唯一命中猫", "替换完成🦀", 1)
    );
}

#[test]
fn external_file_changes_are_not_overwritten_and_unsaved_text_remains_available() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("conflict.rs");
    std::fs::write(&path, "fn original() {}\n").unwrap();
    let mut harness = file_app(&root, &path);
    replace_buffer(&mut harness, "fn unsaved() { /* 保留 */ }\n");
    std::fs::write(&path, "fn external() {}\n").unwrap();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "fn external() {}\n"
    );
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("fn unsaved() { /* 保留 */ }\n")
    );
    assert!(
        harness
            .query_all_by_label_contains("文件已被外部修改")
            .next()
            .is_some()
    );
    harness.get_by_label("未保存");
}

fn painted_text<'a>(harness: &'a Harness<'_, crate::App>) -> Vec<&'a egui::epaint::TextShape> {
    fn collect<'a>(shape: &'a egui::Shape, result: &mut Vec<&'a egui::epaint::TextShape>) {
        match shape {
            egui::Shape::Text(text) => result.push(text),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, result);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    for shape in &harness.output().shapes {
        collect(&shape.shape, &mut result);
    }
    result
}

#[test]
fn clearing_an_open_note_updates_its_visible_buffer_without_changing_the_file() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("target.txt");
    std::fs::write(&path, "real file\n").unwrap();
    let notes_file = directory.path().join("notes.json");
    let mut notes = crate::notes::Notes::from_file(notes_file.clone());
    notes.set(&path, "old note 中文\n".to_owned()).unwrap();
    let mut harness = file_app(&root, &path);
    replace_buffer(&mut harness, "unsaved file edit\n");
    harness.get_by_label("更多").click();
    harness.run();
    harness.get_by_label("备注").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("old note 中文\n")
    );
    harness.get_by_label("思维导图").click();
    harness.set_size(egui::vec2(2200.0, 900.0));
    harness.run();
    harness.get_all_by_label("适配").next().unwrap().click();
    harness.run();
    // The map draws nodes itself; use the actual painted filename to right-click it.
    let node = painted_text(&harness)
        .into_iter()
        .filter(|shape| shape.galley.job.text == "target.txt")
        .max_by(|left, right| left.pos.y.total_cmp(&right.pos.y))
        .expect("target file must be visible in the map")
        .visual_bounding_rect()
        .center();
    harness.event(egui::Event::PointerMoved(node));
    harness.event(egui::Event::PointerButton {
        pos: node,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.event(egui::Event::PointerButton {
        pos: node,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    harness.run();
    capture(&mut harness, "editor-clear-menu");
    harness.get_by_label("清除备注").click();
    harness.run();
    harness.get_by_label("备注 · target.txt").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("")
    );
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&notes_file).unwrap()).unwrap();
    assert!(persisted.get(path.to_str().unwrap()).is_none());
    replace_buffer(&mut harness, "new note\n");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&notes_file).unwrap()).unwrap();
    assert_eq!(persisted[path.to_str().unwrap()], "new note\n");
    harness.get_by_label("target.txt").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("unsaved file edit\n")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "real file\n");
}

#[test]
fn hidden_note_autosaves_and_failed_close_keeps_buffer_for_retry() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("target.txt");
    std::fs::write(&path, "source stays untouched\n").unwrap();
    let store = directory.path().join("notes.json");
    let mut notes = crate::notes::Notes::from_file(store.clone());
    notes.set(&path, "previous note".to_owned()).unwrap();
    let mut harness = file_app(&root, &path);
    replace_buffer(&mut harness, "unsaved file buffer\n");
    harness.get_by_label("更多").click();
    harness.run();
    harness.get_by_label("备注").click();
    harness.run();
    replace_buffer(&mut harness, "hidden note 中文🦀");
    harness.get_by_label("target.txt").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("unsaved file buffer\n")
    );
    // Exercise the actual realtime debounce while the note is not rendered.
    // A bounded frame loop observes persistence; it does not sleep past a guess.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while crate::notes::Notes::from_file(store.clone()).get(&path) != Some("hidden note 中文🦀")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "hidden note must autosave within its debounce"
        );
        harness.step();
    }
    harness.get_by_label("备注 · target.txt").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("hidden note 中文🦀")
    );
    replace_buffer(&mut harness, "retry close café🦀");
    let original_permissions = std::fs::metadata(&store).unwrap().permissions();
    let mut readonly = original_permissions.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&store, readonly).unwrap();
    harness.key_press(Key::Escape);
    harness.run();
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("retry close café🦀")
    );
    assert!(harness.query_all_by_label_contains("失败").next().is_some());
    assert_eq!(
        crate::notes::Notes::from_file(store.clone()).get(&path),
        Some("hidden note 中文🦀")
    );
    capture(&mut harness, "editor-note-failed-close");
    std::fs::set_permissions(&store, original_permissions).unwrap();
    harness.get_by_label("文档内容").focus();
    harness.run();
    harness.key_press(Key::Escape);
    harness.run();
    assert_eq!(
        crate::notes::Notes::from_file(store).get(&path),
        Some("retry close café🦀")
    );
    assert!(harness.query_by_label("备注 · target.txt").is_none());
    assert_eq!(
        harness.get_by_label("文档内容").value().as_deref(),
        Some("unsaved file buffer\n")
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "source stays untouched\n"
    );
}

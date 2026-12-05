//! User-facing workbench interactions against the actual App and filesystem.
use eframe::egui::{self, Key, Modifiers, vec2};
use egui_kittest::{Harness, kittest::Queryable};

pub(super) fn set_interface_scale(app: &mut Harness<'_, crate::App>, value: &str) {
    app.get_by_label("设置").click();
    app.run();
    app.get_by_label("界面缩放").click();
    app.run();
    app.get_by_label(value).click();
    app.run();
    app.get_by_label("关闭设置").click();
    app.run();
    let expected = value.trim_end_matches('%').parse::<f32>().unwrap() / 100.0;
    assert_eq!(
        app.ctx.zoom_factor(),
        expected,
        "the chosen scale must reach the renderer"
    );
}

pub(super) fn more_action(app: &mut Harness<'_, crate::App>, label: &str) {
    app.get_by_label("更多").click();
    app.run();
    app.get_by_label(label).click();
    app.run();
}

#[test]
fn settings_escape_preserves_dirty_document_and_restores_save_shortcut() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("项目资料");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("README.md");
    std::fs::write(&file, "# Original\n").unwrap();
    let path = file.clone();
    let notes = directory.path().join("notes.json");
    let mut app = Harness::builder()
        .with_size(vec2(1100.0, 760.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = crate::App::new(root);
            app.notes = crate::notes::Notes::from_file(notes);
            app.watch_on = false;
            app.watcher = None;
            app.pending_file = Some(path);
            app
        });
    app.run();
    app.get_by_label("文档内容").click();
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.event(egui::Event::Text("# 未保存的草稿\n".into()));
    app.run();
    app.get_by_label("设置").click();
    app.run();
    app.get_by_label("亮色").click();
    app.run();
    app.key_press(Key::Escape);
    app.run();
    assert!(app.query_by_label("关闭设置").is_none());
    assert!(app.query_by_label("保存并关闭").is_none());
    assert_eq!(
        app.get_by_label("文档内容").value().as_deref(),
        Some("# 未保存的草稿\n")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Original\n");
    app.key_press_modifiers(Modifiers::COMMAND, Key::S);
    app.run();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# 未保存的草稿\n");
}

fn session_app(
    root: &std::path::Path,
    storage: &std::path::Path,
    size: egui::Vec2,
    pixels_per_point: f32,
) -> Harness<'static, crate::App> {
    let root = root.to_path_buf();
    let file = root.join("README.md");
    let session = storage.join("session.json");
    let notes = storage.join("notes.json");
    let mut app = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(pixels_per_point)
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |cc| {
            let mut app = crate::App::with_session(
                None,
                root,
                crate::session::SessionStore::new(session),
                &cc.egui_ctx,
            );
            app.notes = crate::notes::Notes::from_file(notes);
            app.watcher = None;
            app.pending_file = Some(file);
            app
        });
    app.run();
    app
}

fn document_font(app: &Harness<'_, crate::App>, content: &str) -> f32 {
    app.output()
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(text) = &shape.shape
                && text.galley.text() == content
            {
                return text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.font_id.size);
            }
            None
        })
        .expect("the real document must be painted")
}

fn assert_map_filename(app: &Harness<'_, crate::App>, name: &str) {
    let tab_bottom = app.get_by_label("思维导图").rect().bottom();
    assert!(
        app.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
            if text.galley.text() == name
                && text.visual_bounding_rect().top() >= tab_bottom
                && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
        }),
        "the scanned filename must actually be readable: {name}"
    );
}

#[test]
fn settings_change_scan_and_editor_output_and_survive_relaunch() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("项目资料");
    std::fs::create_dir(&root).unwrap();
    let content = format!("# Project\n{}\n", "Markdown text 中文 ".repeat(60));
    std::fs::write(root.join("README.md"), &content).unwrap();
    std::fs::write(root.join(".secret.md"), "hidden document\n").unwrap();
    let mut app = session_app(&root, directory.path(), vec2(1200.0, 800.0), 1.0);
    assert_eq!(document_font(&app, &content), 14.0);
    app.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    app.run();
    app.get_by_label("暗色").click();
    app.run();
    crate::workspace_ui_tests::capture(&mut app, "workbench-settings");
    app.get_by_label("隐藏文件").click();
    app.run();
    app.get_by_role_and_label(egui::Role::CheckBox, "自动更新")
        .click();
    app.run();
    app.get_by_label("隐藏文件").hover();
    app.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -400.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    app.run();
    app.get_by_label("自动换行").click();
    app.run();
    app.get_by_role_and_label(egui::Role::Slider, "字号")
        .click();
    app.run();
    app.get_by_label("关闭设置").click();
    app.run();
    let font = document_font(&app, &content);
    assert!(
        font > 14.0,
        "changing the central font control must change rendered document text"
    );
    let text = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == content => Some(text),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        text.galley.rows.len(),
        3,
        "disabling wrap must leave only the source lines"
    );
    assert_map_filename(&app, ".secret.md");
    crate::workspace_ui_tests::capture(&mut app, "workbench-dark");
    std::thread::sleep(std::time::Duration::from_millis(650));
    app.step();
    let saved = crate::session::SessionStore::new(directory.path().join("session.json"))
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(saved.preferences.theme, crate::settings::ThemeSel::Dark);
    assert!(!saved.preferences.watch_on);
    assert!(saved.preferences.show_hidden);
    assert!(!saved.preferences.editor.wrap);
    assert_eq!(saved.preferences.editor.font_size, font);
    drop(app);

    let mut restored = session_app(&root, directory.path(), vec2(1200.0, 800.0), 1.0);
    assert_eq!(document_font(&restored, &content), font);
    assert_map_filename(&restored, ".secret.md");
    restored.get_by_label("设置").click();
    restored.run();
    restored.get_by_label("亮色").click();
    restored.run();
    restored.get_by_label("关闭设置").click();
    restored.run();
    assert_eq!(restored.ctx.theme(), egui::Theme::Light);
    crate::workspace_ui_tests::capture(&mut restored, "workbench-light");
    assert_eq!(
        std::fs::read_to_string(root.join("README.md")).unwrap(),
        content
    );
}

#[test]
fn narrow_high_dpi_keeps_commands_status_and_scale_recovery_reachable() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("long-project-name-".repeat(8));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("README.md"), "# Narrow workspace\n").unwrap();
    let mut app = session_app(&root, directory.path(), vec2(620.0, 400.0), 2.0);
    for scale in ["100%", "200%"] {
        set_interface_scale(&mut app, scale);
        app.set_size(vec2(620.0, 400.0) / app.ctx.zoom_factor());
        app.run();
        let viewport = app.ctx.content_rect();
        let commands: Vec<_> = ["打开", "快速打开", "更多", "设置"]
            .iter()
            .map(|name| app.get_by_label(name).rect())
            .collect();
        for rect in &commands {
            assert!(
                viewport.contains_rect(*rect),
                "command leaves narrow viewport: {rect:?}"
            );
            assert!((rect.center().y - commands[0].center().y).abs() < 1.0);
        }
        assert!(
            commands[1].right() <= commands[2].left(),
            "opposing command groups must not overlap"
        );
        assert!(viewport.contains_rect(app.get_by_label("详情").rect()));
        let details = app.get_by_label("详情").rect();
        let path_text = app
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == root.to_str().unwrap() => {
                    Some(text.visual_bounding_rect().intersect(shape.clip_rect))
                }
                _ => None,
            })
            .expect("the actual long-path status must be painted");
        assert!(
            path_text.right() <= details.left(),
            "path text must not overpaint status actions"
        );
        app.get_by_label("设置").click();
        app.run();
        assert!(viewport.contains_rect(app.get_by_label("关闭设置").rect()));
        crate::workspace_ui_tests::capture(&mut app, &format!("workbench-settings-narrow-{scale}"));
        app.get_by_label("界面缩放").click();
        app.run();
        app.key_press(Key::Escape);
        app.run();
        app.get_by_label("关闭设置");
        app.get_by_label("关闭设置").click();
        app.run();
    }
    set_interface_scale(&mut app, "80%");
    app.run();
    app.get_by_label("保存");
    crate::workspace_ui_tests::capture(&mut app, "workbench-narrow-2x");
}

#[test]
fn directory_errors_and_full_paths_remain_available_from_status_details() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("README.md"), "# Project\n").unwrap();
    let mut app = session_app(&root, directory.path(), vec2(900.0, 640.0), 1.0);
    app.get_by_label("打开").click();
    app.run();
    app.get_by_label("文件夹路径").click();
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    let missing = root.join("missing-directory");
    app.event(egui::Event::Text(missing.to_string_lossy().into_owned()));
    app.run();
    app.get_by_label("打开文件夹").click();
    app.run();
    let missing_path = missing.to_str().unwrap();
    let error = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text().starts_with(missing_path)
                    && text.galley.text().len() > missing_path.len() =>
            {
                Some(text.galley.text().to_owned())
            }
            _ => None,
        })
        .expect("invalid directory has a visible explanation beyond its path");
    app.get_by_label("取消打开").click();
    app.run();
    app.get_by_label("详情").click();
    app.run();
    app.get_all_by_value(&error)
        .next()
        .expect("full error remains available");
    app.get_all_by_value(root.to_str().unwrap())
        .next()
        .expect("full root path is available");
    app.get_by_label("复制目录路径").click();
    crate::navigation_ui_tests::wait_until(&mut app, "copy full directory path", |app| {
        app.output().platform_output.commands.iter().any(|command| {
            matches!(command, egui::OutputCommand::CopyText(text) if text == root.to_str().unwrap())
        })
    });
    app.key_press(Key::Escape);
    app.run();
    app.get_by_label("文档内容");
    assert!(!missing.exists());
}

#[test]
fn more_menu_escape_preserves_preview_and_dirty_editor_and_returns_save_focus() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("README.md");
    std::fs::write(&path, "# Preview original\n").unwrap();
    let mut app = session_app(&root, directory.path(), vec2(1100.0, 760.0), 1.0);
    let position = crate::workspace_ui_tests::painted_filename(&app, "README.md").center();
    app.hover_at(position);
    for pressed in [true, false] {
        app.event(egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    app.run();
    app.key_press(Key::Space);
    app.run();
    app.get_by_label("关闭预览");
    app.get_by_label("文档内容").click();
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.event(egui::Event::Text("# Draft after menu\n".into()));
    app.run();
    app.get_by_label("更多").click();
    app.run();
    app.get_by_label("重扫");
    app.key_press(Key::Escape);
    app.run();
    assert!(app.query_by_label("重扫").is_none());
    app.get_by_label("关闭预览");
    assert!(app.query_by_label("保存并关闭").is_none());
    assert_eq!(
        app.get_by_label("文档内容").value().as_deref(),
        Some("# Draft after menu\n")
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# Preview original\n"
    );
    app.key_press_modifiers(Modifiers::COMMAND, Key::S);
    app.run();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# Draft after menu\n"
    );
}

#[test]
fn window_close_dismisses_more_menu_and_keeps_dirty_confirmation_operable() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("README.md");
    std::fs::write(&path, "# Original\n").unwrap();
    let mut app = session_app(&root, directory.path(), vec2(1100.0, 760.0), 1.0);
    app.get_by_label("文档内容").click();
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.event(egui::Event::Text("# Retained draft\n".into()));
    app.run();
    app.get_by_label("更多").click();
    app.run();
    app.get_by_label("重扫");
    app.input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    app.step();
    app.run();
    assert!(
        app.query_by_label("重扫").is_none(),
        "window close must dismiss transient actions"
    );
    app.get_by_label("取消").click();
    app.run();
    assert!(app.query_by_label("保存并关闭").is_none());
    assert_eq!(
        app.get_by_label("文档内容").value().as_deref(),
        Some("# Retained draft\n")
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "# Original\n");
}

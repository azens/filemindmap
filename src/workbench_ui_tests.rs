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
        assert!(
            app.state().toolbar_height <= 74.0,
            "toolbar must fit two compact rows, not padded header bands"
        );
        assert!(
            viewport.bottom() - app.get_by_label("详情").rect().top() <= 26.0,
            "status content must sit in a compact bottom rail"
        );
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
    crate::navigation_ui_tests::wait_until(
        &mut app,
        "preview load before menu interaction",
        |app| app.query_by_label("关闭预览").is_some() && app.query_by_value("加载中…").is_none(),
    );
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

fn choose_theme(app: &mut Harness<'_, crate::App>, label: &str) {
    app.get_by_label("设置").click();
    app.run();
    app.get_by_label(label).click();
    app.run();
    app.get_by_label("关闭设置").click();
    app.run();
}

fn luminance(rgb: [u8; 3]) -> f32 {
    let linear = rgb.map(|channel| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722
}

fn assert_preview_surface(
    app: &mut Harness<'_, crate::App>,
    content: &str,
    light: bool,
    capture: &str,
) {
    let image = app.render().expect("render the actual App preview");
    if let Some(directory) = std::env::var_os("FMM_UI_CAPTURE_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        image
            .save(directory.join(format!("{capture}.png")))
            .unwrap();
    }
    // This is the renderer's untouched RGBA output, not an image backed with an
    // invented light color: transparent content is exactly the reported bug.
    let background = image.get_pixel(image.width() * 3 / 4, image.height() / 2).0;
    assert_eq!(
        background[3], 255,
        "preview must paint its own opaque surface instead of exposing the native near-black clear"
    );
    let background_luminance = luminance([background[0], background[1], background[2]]);
    assert!(
        if light {
            background_luminance > 0.8
        } else {
            background_luminance < 0.05
        },
        "preview surface must follow the selected appearance: {background:?}"
    );
    let (text, clip) = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == content => {
                Some((text, shape.clip_rect))
            }
            _ => None,
        })
        .expect("real preview text must be painted");
    let foreground = text.galley.job.sections[0].format.color;
    let foreground_luminance = luminance([foreground.r(), foreground.g(), foreground.b()]);
    let contrast = (foreground_luminance.max(background_luminance) + 0.05)
        / (foreground_luminance.min(background_luminance) + 0.05);
    assert!(
        contrast >= 4.5,
        "preview text must be readable on its painted surface: {contrast}"
    );
    let bounds = text.visual_bounding_rect().intersect(clip);
    let scale = app.ctx.pixels_per_point();
    let bounds = bounds.intersect(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(image.width() as f32, image.height() as f32) / scale,
    ));
    let mut glyph_pixels = 0;
    for y in (bounds.top() * scale).ceil() as u32..(bounds.bottom() * scale).floor() as u32 {
        for x in (bounds.left() * scale).ceil() as u32..(bounds.right() * scale).floor() as u32 {
            let pixel = image.get_pixel(x, y).0;
            let value = luminance([pixel[0], pixel[1], pixel[2]]);
            if (value - background_luminance).abs() > 0.2 {
                glyph_pixels += 1;
            }
        }
    }
    assert!(
        glyph_pixels > 40,
        "preview must rasterize contrasting, visible glyphs"
    );
    // Exercise the native renderer contract too: headless kittest itself always
    // clears to transparent and therefore cannot establish the native clear.
    let clear = eframe::App::clear_color(app.state(), &app.ctx.global_style().visuals);
    assert_eq!(clear[3], 1.0, "the native window background must be opaque");
    assert!(
        if light {
            clear[0] > 0.9
        } else {
            clear[0] < 0.1
        },
        "native clear must follow the visible content theme: {clear:?}"
    );
}

#[test]
fn preview_theme_switches_paint_readable_surfaces_and_native_backgrounds() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("README.md");
    let content = "# Theme preview\nReadable Markdown on the actual preview surface.";
    std::fs::write(&path, content).unwrap();
    let notes = directory.path().join("notes.json");
    let mut app = Harness::builder()
        .with_size(vec2(1100.0, 760.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = crate::App::new(root);
            app.notes = crate::notes::Notes::from_file(notes);
            app.watch_on = false;
            app.watcher = None;
            app.selected = Some(path);
            app
        });
    app.run();
    app.key_press(Key::Space);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while app.query_by_value(content).is_none() {
        app.step();
        assert!(
            std::time::Instant::now() < deadline,
            "actual preview must finish loading"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.run();
    // Fresh installs follow the OS before the user makes any appearance choice.
    for (theme, light) in [(egui::Theme::Dark, false), (egui::Theme::Light, true)] {
        app.input_mut().system_theme = Some(theme);
        app.step();
        app.run();
        assert_map_pen(&app, "README.md", true);
        assert_preview_surface(
            &mut app,
            content,
            light,
            if light {
                "handdrawn-default-system-light"
            } else {
                "handdrawn-default-system-dark"
            },
        );
    }
    for (style, slug, hand_drawn) in [("简约", "neutral", false), ("手绘", "handdrawn", true)] {
        app.get_by_label("设置").click();
        app.run();
        app.get_by_label(style).click();
        app.run();
        crate::workspace_ui_tests::capture(&mut app, &format!("{slug}-settings"));
        app.get_by_label("关闭设置").click();
        app.run();
        assert_map_pen(&app, "README.md", hand_drawn);
        for (label, theme, light, brightness) in [
            ("亮色", egui::Theme::Dark, true, "light"),
            ("暗色", egui::Theme::Light, false, "dark"),
        ] {
            choose_theme(&mut app, label);
            // Explicit brightness must ignore even a live, contrary OS change.
            app.input_mut().system_theme = Some(theme);
            app.step();
            app.run();
            assert_preview_surface(
                &mut app,
                content,
                light,
                &format!("{slug}-{brightness}-preview"),
            );
        }
        choose_theme(&mut app, "系统");
        for (theme, light, brightness) in [
            (egui::Theme::Dark, false, "dark"),
            (egui::Theme::Light, true, "light"),
        ] {
            app.input_mut().system_theme = Some(theme);
            app.step();
            app.run();
            assert_preview_surface(
                &mut app,
                content,
                light,
                &format!("{slug}-system-{brightness}-preview"),
            );
        }
    }
    crate::workspace_ui_tests::capture(&mut app, "preview-2to1-open-light");
    app.get_by_label("关闭预览").click();
    app.run();
    assert!(app.query_by_label("预览").is_none());
    app.get_by_label("思维导图");
    crate::workspace_ui_tests::capture(&mut app, "preview-closed-full-map-light");
    assert_eq!(
        std::fs::read_to_string(directory.path().join("project/README.md")).unwrap(),
        content
    );
}

pub(super) fn select_map_file(app: &mut Harness<'_, crate::App>, filename: &str) {
    let map_top = app.get_by_label("思维导图").rect().bottom();
    let position = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == filename
                    && text.visual_bounding_rect().top() >= map_top =>
            {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("the real map must paint the filename");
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
}

fn assert_selected_map_card(app: &Harness<'_, crate::App>, filename: &str) {
    let map_top = app.get_by_label("思维导图").rect().bottom();
    let name = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == filename
                    && text.visual_bounding_rect().top() >= map_top =>
            {
                Some(text)
            }
            _ => None,
        })
        .expect("selected map filename must be painted");
    let bounds = name.visual_bounding_rect();
    let card = app
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.rect.contains_rect(bounds) && rect.fill.is_opaque() => {
                Some(rect)
            }
            _ => None,
        })
        .min_by(|left, right| left.rect.area().total_cmp(&right.rect.area()))
        .expect("the filename must have an actual painted card surface");
    let background = luminance([card.fill.r(), card.fill.g(), card.fill.b()]);
    let mut text_count = 0;
    for text in app
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if card.rect.contains_rect(text.visual_bounding_rect()) => {
                Some(text)
            }
            _ => None,
        })
    {
        let color = text.galley.job.sections[0].format.color;
        let foreground = luminance([color.r(), color.g(), color.b()]);
        let surface = app
            .output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.fill.is_opaque()
                        && rect.rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .min_by(|left, right| left.rect.area().total_cmp(&right.rect.area()))
            .expect("each label must have its actual painted background");
        let background = luminance([surface.fill.r(), surface.fill.g(), surface.fill.b()]);
        let contrast = (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05);
        assert!(
            contrast >= 4.5,
            "map filename and metadata must remain legible: {} ({contrast})",
            text.galley.text()
        );
        text_count += 1;
    }
    assert!(
        text_count >= 2,
        "the real card must include filename and file metadata"
    );
    let stroke = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.rect == card.rect && rect.stroke.width > 0.0 => {
                Some(rect.stroke)
            }
            _ => None,
        })
        .expect("the selected node must paint its selection outline");
    let foreground = luminance([stroke.color.r(), stroke.color.g(), stroke.color.b()]);
    assert!(
        (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05) >= 3.0,
        "the selected node outline must contrast with its card"
    );
}

#[test]
fn muted_branch_cards_remain_distinct_and_readable_in_both_appearances() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("项目笔记");
    std::fs::create_dir(&root).unwrap();
    let names = [
        "01-项目.md",
        "02-灵感.md",
        "03-日记.md",
        "04-研究.md",
        "05-计划.md",
        "06-资料.md",
    ];
    for name in names {
        std::fs::write(root.join(name), "# Notes\n").unwrap();
    }
    let notes = directory.path().join("notes.json");
    let mut app = Harness::builder()
        .with_size(vec2(1200.0, 800.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = crate::App::new(root);
            app.notes = crate::notes::Notes::from_file(notes);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    app.run();
    for (theme, light, capture) in [
        ("亮色", true, "morandi-light"),
        ("暗色", false, "morandi-dark"),
    ] {
        choose_theme(&mut app, theme);
        let mut colors = std::collections::HashSet::new();
        for name in names {
            let position = app
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == name => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            app.hover_at(position);
            app.run();
            assert_selected_map_card(&app, name);
            select_map_file(&mut app, name);
            assert_selected_map_card(&app, name);
            let text = app
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == name => Some(text),
                    _ => None,
                })
                .unwrap();
            let surface = app
                .output()
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill.is_opaque()
                            && rect.rect.contains_rect(text.visual_bounding_rect()) =>
                    {
                        Some(rect)
                    }
                    _ => None,
                })
                .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                .unwrap();
            let rgb = [surface.fill.r(), surface.fill.g(), surface.fill.b()];
            let spread = rgb.iter().max().unwrap() - rgb.iter().min().unwrap();
            assert!(
                spread <= 40,
                "card colors must remain grey-toned, not vivid: {rgb:?}"
            );
            assert!(if light {
                luminance(rgb) > 0.65
            } else {
                luminance(rgb) < 0.1
            });
            colors.insert(rgb);
        }
        assert_eq!(
            colors.len(),
            names.len(),
            "neighboring branches need distinct pastel families"
        );
        crate::workspace_ui_tests::capture(&mut app, capture);
    }
}

#[test]
fn image_and_information_previews_and_selected_map_follow_appearance() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let picture = root.join("sample.png");
    // Transparent image pixels must expose the themed preview, not black.
    let mut pixels = image::RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 0]));
    for y in 8..24 {
        for x in 8..24 {
            pixels.put_pixel(x, y, image::Rgba([230, 40, 90, 255]));
        }
    }
    pixels.save(&picture).unwrap();
    let binary = root.join("sample.exe");
    std::fs::write(&binary, [0, 1, 2, 3]).unwrap();
    let notes = directory.path().join("notes.json");
    let mut app = Harness::builder()
        .with_size(vec2(1100.0, 760.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = crate::App::new(root);
            app.notes = crate::notes::Notes::from_file(notes);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    app.run();
    for (style, slug, label, light) in [
        ("手绘", "handdrawn", "亮色", true),
        ("手绘", "handdrawn", "暗色", false),
        ("简约", "neutral", "亮色", true),
        ("简约", "neutral", "暗色", false),
    ] {
        choose_theme(&mut app, style);
        choose_theme(&mut app, label);
        select_map_file(&mut app, "project");
        assert_selected_map_card(&app, "project");
        // A directory click toggles expansion; reopen it before selecting files.
        select_map_file(&mut app, "project");
        select_map_file(&mut app, "sample.png");
        assert_selected_map_card(&app, "sample.png");
        assert_map_pen(&app, "sample.png", style == "手绘");
        app.key_press(Key::Space);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let bounds = loop {
            app.step();
            if let Some(bounds) = app
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
                    _ => None,
                })
            {
                break bounds;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "actual PNG preview must load"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        app.run();
        assert_preview_surface(
            &mut app,
            "sample.png",
            light,
            &format!("{slug}-{}-image", if light { "light" } else { "dark" }),
        );
        let rendered = app.render().unwrap();
        let center = bounds.center() * app.ctx.pixels_per_point();
        let center_pixel = rendered.get_pixel(center.x as u32, center.y as u32).0;
        assert!(
            center_pixel[0] > 200 && center_pixel[1] < 80,
            "the real decoded image must be visible"
        );
        let corner = (bounds.left_top() + vec2(2.0, 2.0)) * app.ctx.pixels_per_point();
        let corner_pixel = rendered.get_pixel(corner.x as u32, corner.y as u32).0;
        assert_eq!(
            corner_pixel[3], 255,
            "transparent image pixels must have an opaque workspace backing"
        );
        let value = luminance([corner_pixel[0], corner_pixel[1], corner_pixel[2]]);
        assert!(
            if light { value > 0.8 } else { value < 0.05 },
            "transparent image pixels must expose the current theme"
        );
        app.get_by_label("关闭预览").click();
        app.run();
        select_map_file(&mut app, "sample.exe");
        assert_selected_map_card(&app, "sample.exe");
        app.key_press(Key::Space);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let info = loop {
            app.step();
            if let Some(info) = app
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text().contains("二进制文件，不做内容预览。") =>
                    {
                        Some(text.galley.text().to_owned())
                    }
                    _ => None,
                })
            {
                break info;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "actual file information must load"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        app.run();
        assert!(
            info.contains(&binary.display().to_string()),
            "information must identify the real file"
        );
        assert_preview_surface(
            &mut app,
            &info,
            light,
            &format!("{slug}-{}-info", if light { "light" } else { "dark" }),
        );
        app.get_by_label("关闭预览").click();
        app.run();
    }
}

/// Inspect the real map card's ink, not global widget-style implementation details.
fn assert_map_pen(app: &Harness<'_, crate::App>, filename: &str, hand_drawn: bool) {
    let map_top = app.get_by_label("思维导图").rect().bottom();
    let bounds = app
        .output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if text.galley.text() == filename
                    && text.visual_bounding_rect().top() >= map_top =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
        .expect("real map filename");
    let card = app
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect) if rect.fill.is_opaque() && rect.rect.contains_rect(bounds) => {
                Some(rect.rect)
            }
            _ => None,
        })
        .min_by(|a, b| a.area().total_cmp(&b.area()))
        .expect("opaque map card");
    let has_pen_edge = app.output().shapes.iter().any(|shape| {
        let egui::Shape::Path(path) = &shape.shape else {
            return false;
        };
        if !path.closed
            || path.points.len() < 12
            || !path
                .points
                .iter()
                .all(|point| card.expand(2.0).contains(*point))
        {
            return false;
        }
        let top: Vec<f32> = path
            .points
            .iter()
            .filter(|point| {
                point.x > card.left() + card.width() * 0.2
                    && point.x < card.right() - card.width() * 0.2
                    && (point.y - card.top()).abs() < 2.0
            })
            .map(|point| point.y)
            .collect();
        let min = top.iter().copied().fold(f32::INFINITY, f32::min);
        let max = top.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        max - min > 0.1
    });
    assert_eq!(
        has_pen_edge, hand_drawn,
        "the actual map outline must change with the chosen style"
    );
}

#[test]
fn style_and_brightness_survive_session_relaunch_without_losing_draft_focus_or_undo() {
    let _guard = crate::ui_test_support::rendering_guard();
    for (style_label, style) in [
        ("简约", crate::settings::StyleSel::Neutral),
        ("手绘", crate::settings::StyleSel::HandDrawn),
    ] {
        for (brightness_label, brightness) in [
            ("亮色", crate::settings::ThemeSel::Light),
            ("暗色", crate::settings::ThemeSel::Dark),
            ("系统", crate::settings::ThemeSel::System),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("project");
            std::fs::create_dir(&root).unwrap();
            let file = root.join("README.md");
            let original = "# Original\n";
            let draft = "# Retained draft\n";
            std::fs::write(&file, original).unwrap();
            let mut app = session_app(&root, directory.path(), vec2(1200.0, 800.0), 1.0);
            app.get_by_label("文档内容").click();
            app.run();
            app.key_press_modifiers(Modifiers::COMMAND, Key::A);
            app.event(egui::Event::Text(draft.into()));
            app.run();
            // Cross styles in both directions while retaining the same editor.
            for label in [
                if style_label == "手绘" {
                    "简约"
                } else {
                    "手绘"
                },
                style_label,
            ] {
                app.get_by_label("设置").click();
                app.run();
                app.get_by_label(label).click();
                app.run();
                app.get_by_label(brightness_label).click();
                app.run();
                app.key_press(Key::Escape);
                app.run();
                assert_eq!(app.get_by_label("文档内容").value().as_deref(), Some(draft));
                assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
            }
            // No source click: settings must return keyboard focus and preserve undo.
            app.key_press_modifiers(Modifiers::COMMAND, Key::Z);
            app.run();
            assert_eq!(
                app.get_by_label("文档内容").value().as_deref(),
                Some(original)
            );
            app.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
            app.run();
            assert_eq!(app.get_by_label("文档内容").value().as_deref(), Some(draft));
            app.key_press_modifiers(Modifiers::COMMAND, Key::S);
            app.run();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), draft);
            std::thread::sleep(std::time::Duration::from_millis(650));
            app.step();
            let saved = crate::session::SessionStore::new(directory.path().join("session.json"))
                .load()
                .unwrap()
                .unwrap();
            assert_eq!(saved.preferences.style, style);
            assert_eq!(saved.preferences.theme, brightness);
            drop(app);
            let mut restored = session_app(&root, directory.path(), vec2(1200.0, 800.0), 1.0);
            assert_eq!(
                restored.get_by_label("文档内容").value().as_deref(),
                Some(draft)
            );
            assert_map_pen(
                &restored,
                "README.md",
                style == crate::settings::StyleSel::HandDrawn,
            );
            for system_theme in [egui::Theme::Dark, egui::Theme::Light] {
                restored.input_mut().system_theme = Some(system_theme);
                restored.step();
                restored.run();
                let expected = match brightness {
                    crate::settings::ThemeSel::Light => egui::Theme::Light,
                    crate::settings::ThemeSel::Dark => egui::Theme::Dark,
                    crate::settings::ThemeSel::System => system_theme,
                };
                assert_eq!(restored.ctx.theme(), expected);
            }
        }
    }
}

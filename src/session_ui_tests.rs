//! Session regressions launch the actual App twice against real temporary storage.
use std::path::{Path, PathBuf};

use eframe::egui::{self, vec2};
use egui_kittest::{Harness, kittest::Queryable};

use crate::{App, notes::Notes, session::SessionStore};

fn launch(
    root_override: Option<PathBuf>,
    fallback: PathBuf,
    session_file: PathBuf,
    notes_file: PathBuf,
) -> Harness<'static, App> {
    let mut harness = Harness::builder()
        .with_size(vec2(1400.0, 880.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |cc| {
            let mut app = App::with_session(
                root_override,
                fallback,
                SessionStore::new(session_file),
                &cc.egui_ctx,
            );
            app.notes = Notes::from_file(notes_file);
            app.watcher = None;
            app
        });
    // Harness sizes are egui points; hold native window pixels constant across zoomed launches.
    harness.set_size(vec2(1400.0, 880.0) / harness.ctx.zoom_factor());
    harness.run();
    harness
}

fn request_close(harness: &mut Harness<'_, App>) {
    harness
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    harness.step();
}

fn assert_painted(harness: &Harness<'_, App>, expected: &str) {
    assert!(
        harness.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == expected)
        }),
        "expected visible text: {expected}"
    );
}

fn assert_root(harness: &mut Harness<'_, App>, root: &Path) {
    harness.get_by_label("打开").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文件夹路径").value().as_deref(),
        root.to_str(),
        "the restored directory remains available from its explicit input"
    );
    harness.get_by_label("取消打开").click();
    harness.run();
}

#[test]
fn preview_pane_only_returns_after_a_new_preview_request_on_relaunch() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    const CONTENT: &str = "preview survives as a file\nnot as an empty pane\n";
    std::fs::write(root.join("alpha.txt"), CONTENT).unwrap();
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(root.clone()),
        root.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    assert!(first.query_by_label("预览").is_none());
    first.key_press(egui::Key::Space);
    first.run();
    assert!(first.query_by_label("预览").is_none());
    assert!(first.query_by_label("选中节点后按空格预览").is_none());
    open_file(&mut first, "alpha.txt", CONTENT);
    crate::workbench_ui_tests::select_map_file(&mut first, "alpha.txt");
    first.key_press(egui::Key::Space);
    crate::navigation_ui_tests::wait_until(&mut first, "actual preview content", |app| {
        app.query_by_value(CONTENT.trim_end()).is_some()
    });
    first.get_by_label("关闭预览");
    request_close(&mut first);
    wait_for_close_command(&mut first);
    drop(first);

    let mut restored = launch(None, root, session_file, notes_file);
    restored.get_by_value(CONTENT);
    assert!(restored.query_by_label("预览").is_none());
    assert!(restored.query_by_label("关闭预览").is_none());
    assert!(restored.query_by_label("选中节点后按空格预览").is_none());
    crate::workbench_ui_tests::select_map_file(&mut restored, "alpha.txt");
    restored.key_press(egui::Key::Space);
    crate::navigation_ui_tests::wait_until(&mut restored, "new preview after relaunch", |app| {
        app.query_by_value(CONTENT.trim_end()).is_some()
    });
    restored.get_by_label("关闭预览");
    restored.get_by_value(CONTENT);
    restored.key_press(egui::Key::Escape);
    restored.run();
    assert!(restored.query_by_label("预览").is_none());
    restored.get_by_value(CONTENT);
}

#[test]
fn relaunch_restores_recent_root_and_interface_scale() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("项目甲");
    let fallback = directory.path().join("另一个目录");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&fallback).unwrap();
    std::fs::write(root.join("README.md"), "# Project A\n").unwrap();
    let session_file = directory.path().join("config/session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(root.clone()),
        fallback.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    crate::workbench_ui_tests::set_interface_scale(&mut first, "150%");
    assert_painted(&first, "界面 150%");
    request_close(&mut first);
    drop(first);

    let mut restored = launch(None, fallback, session_file, notes_file);
    assert_root(&mut restored, &root);
    assert_painted(&restored, "界面 150%");
    crate::workspace_ui_tests::capture(&mut restored, "session-restored-root-scale");
}

pub(super) fn open_file(harness: &mut Harness<'_, App>, name: &str, content: &str) {
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::P);
    harness.step();
    harness.event(egui::Event::Text(name.to_owned()));
    crate::navigation_ui_tests::wait_until(harness, "session fixture file result", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, name)
            .is_some()
    });
    harness.key_press(egui::Key::Enter);
    crate::navigation_ui_tests::wait_until(harness, "session fixture opened file", |harness| {
        harness.query_by_label("搜索工作区文件").is_none()
            && crate::navigation_ui_tests::has_document(harness, content)
    });
}

fn replace_document(harness: &mut Harness<'_, App>, content: &str) {
    harness.get_by_label("文档内容").click();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.event(egui::Event::Text(content.to_owned()));
    harness.run();
    assert!(crate::navigation_ui_tests::has_document(harness, content));
}

#[test]
fn cancelled_window_close_retains_all_tabs_and_save_close_restores_them() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.txt");
    std::fs::write(&alpha, "# Alpha\n").unwrap();
    std::fs::write(&beta, "Beta\n").unwrap();
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(root.clone()),
        root.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    open_file(&mut first, "alpha.md", "# Alpha\n");
    open_file(&mut first, "beta.txt", "Beta\n");
    first.get_by_label("alpha.md").click();
    first.run();
    const UNSAVED: &str = "# Unsaved private draft\n";
    replace_document(&mut first, UNSAVED);
    request_close(&mut first);
    first.get_by_label("取消").click();
    first.run();
    first.get_by_label("beta.txt");
    assert!(crate::navigation_ui_tests::has_document(&first, UNSAVED));
    assert_eq!(std::fs::read_to_string(&alpha).unwrap(), "# Alpha\n");
    assert!(
        !std::fs::read_to_string(&session_file)
            .unwrap()
            .contains(UNSAVED)
    );
    request_close(&mut first);
    first.get_by_label("保存并关闭").click();
    wait_for_close_command(&mut first);
    assert_eq!(std::fs::read_to_string(&alpha).unwrap(), UNSAVED);
    drop(first);

    let mut restored = launch(None, root, session_file, notes_file);
    restored.get_by_label("alpha.md");
    restored.get_by_label("beta.txt").click();
    restored.run();
    assert!(crate::navigation_ui_tests::has_document(
        &restored, "Beta\n"
    ));
    restored.get_by_label("alpha.md").click();
    restored.run();
    assert!(crate::navigation_ui_tests::has_document(&restored, UNSAVED));
}

fn wait_for_close_command(harness: &mut Harness<'_, App>) {
    // A native runner destroys the window on Close; a headless harness does not.
    crate::navigation_ui_tests::wait_until(harness, "accepted native window close", |harness| {
        harness
            .output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|output| {
                output
                    .commands
                    .iter()
                    .any(|command| matches!(command, egui::ViewportCommand::Close))
            })
    });
}

#[test]
fn running_app_checkpoints_documents_and_scale_without_window_close() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    let fallback = directory.path().join("fallback");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&fallback).unwrap();
    std::fs::write(root.join("draft.md"), "# Saved draft\n").unwrap();
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(root.clone()),
        fallback.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    open_file(&mut first, "draft.md", "# Saved draft\n");
    crate::workbench_ui_tests::set_interface_scale(&mut first, "125%");
    std::thread::sleep(std::time::Duration::from_millis(650));
    first.step();
    let stored = SessionStore::new(session_file.clone())
        .load()
        .unwrap()
        .expect("the running application must checkpoint before exit");
    assert_eq!(stored.root, root);
    assert_eq!(stored.ui_scale, 1.25);
    drop(first); // No close event: only the running application's checkpoint can restore this.

    let mut restored = launch(None, fallback, session_file, notes_file);
    assert_root(&mut restored, &root);
    restored.get_by_label("draft.md");
    assert!(crate::navigation_ui_tests::has_document(
        &restored,
        "# Saved draft\n"
    ));
    assert_painted(&restored, "界面 125%");
}

#[test]
fn corrupt_configuration_stays_intact_until_explicit_backup_reset() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    let config_dir = directory.path().join("config");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&config_dir).unwrap();
    let session_file = config_dir.join("session.json");
    let original = b"broken configuration \xff";
    std::fs::write(&session_file, original).unwrap();
    let mut app = launch(
        None,
        root.clone(),
        session_file.clone(),
        directory.path().join("notes.json"),
    );
    std::thread::sleep(std::time::Duration::from_millis(650));
    app.step();
    assert_eq!(std::fs::read(&session_file).unwrap(), original);
    assert!(
        app.query_by_label("备份并重置配置").is_some(),
        "invalid configuration needs a visible, non-destructive recovery action"
    );
    app.get_by_label("备份并重置配置").click();
    app.run();
    let state = SessionStore::new(session_file.clone())
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(state.root, root);
    assert!(
        std::fs::read_dir(config_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry.path() != session_file
                    && std::fs::read(entry.path()).ok().as_deref() == Some(original)
            }),
        "the original invalid bytes must remain available in a real backup"
    );
    assert!(app.query_by_label("重试保存工作区").is_none());
    crate::workspace_ui_tests::capture(&mut app, "session-backup-reset");
}

#[test]
fn ignoring_failed_session_save_still_requires_dirty_document_confirmation() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("draft.md");
    std::fs::write(&file, "# Original\n").unwrap();
    let session_file = directory.path().join("session.json");
    const INVALID: &[u8] = b"invalid existing session";
    std::fs::write(&session_file, INVALID).unwrap();
    let mut app = launch(
        Some(root.clone()),
        root,
        session_file.clone(),
        directory.path().join("notes.json"),
    );
    open_file(&mut app, "draft.md", "# Original\n");
    replace_document(&mut app, "# Private unsaved text\n");
    request_close(&mut app);
    app.get_by_label("不保存工作区，继续退出").click();
    app.run();
    app.get_by_label("取消");
    assert!(
        !app.output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .unwrap()
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::Close)),
        "skipping preference persistence must never bypass dirty-file protection"
    );
    app.get_by_label("取消").click();
    app.run();
    assert!(crate::navigation_ui_tests::has_document(
        &app,
        "# Private unsaved text\n"
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Original\n");
    assert_eq!(std::fs::read(&session_file).unwrap(), INVALID);
    request_close(&mut app);
    app.get_by_label("不保存工作区，继续退出").click();
    app.run();
    app.get_by_label("放弃更改").click();
    wait_for_close_command(&mut app);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Original\n");
    assert_eq!(std::fs::read(&session_file).unwrap(), INVALID);
}

#[test]
fn readonly_session_reports_failure_and_explicit_retry_saves_current_view() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let session_file = directory.path().join("session.json");
    let initial = crate::session::SessionState {
        root: root.clone(),
        ui_scale: 1.0,
        workspace: crate::workspace::Workspace::default().snapshot(),
        preferences: Default::default(),
    };
    SessionStore::new(session_file.clone())
        .save(&initial)
        .unwrap();
    let original = std::fs::read(&session_file).unwrap();
    let permissions = std::fs::metadata(&session_file).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&session_file, readonly).unwrap();
    let mut app = launch(
        None,
        root,
        session_file.clone(),
        directory.path().join("notes.json"),
    );
    std::thread::sleep(std::time::Duration::from_millis(650));
    app.step();
    assert!(
        app.query_by_label("重试保存工作区").is_none(),
        "unchanged frames must not attempt a write"
    );
    crate::workbench_ui_tests::set_interface_scale(&mut app, "80%");
    std::thread::sleep(std::time::Duration::from_millis(650));
    app.run();
    assert_eq!(std::fs::read(&session_file).unwrap(), original);
    app.get_by_label("重试保存工作区");
    std::fs::set_permissions(&session_file, permissions).unwrap();
    app.get_by_label("重试保存工作区").click();
    app.run();
    assert!(app.query_by_label("重试保存工作区").is_none());
    assert_eq!(
        SessionStore::new(session_file)
            .load()
            .unwrap()
            .unwrap()
            .ui_scale,
        0.8
    );
}

#[test]
fn explicit_directory_uses_fresh_documents_but_retains_global_scale() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let previous = directory.path().join("previous");
    let requested = directory.path().join("requested");
    std::fs::create_dir(&previous).unwrap();
    std::fs::create_dir(&requested).unwrap();
    std::fs::write(previous.join("old.md"), "# Previous project\n").unwrap();
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(previous.clone()),
        previous.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    open_file(&mut first, "old.md", "# Previous project\n");
    crate::workbench_ui_tests::set_interface_scale(&mut first, "150%");
    request_close(&mut first);
    wait_for_close_command(&mut first);
    drop(first);
    let mut app = launch(Some(requested.clone()), previous, session_file, notes_file);
    assert_root(&mut app, &requested);
    assert!(app.query_by_label("old.md").is_none());
    assert_painted(&app, "界面 150%");
}

#[test]
fn missing_restored_root_and_document_remain_visible_without_creating_files() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("removed-project");
    let fallback = directory.path().join("unrelated");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&fallback).unwrap();
    let file = root.join("missing.md");
    std::fs::write(&file, "# Before removal\n").unwrap();
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(root.clone()),
        fallback.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    open_file(&mut first, "missing.md", "# Before removal\n");
    request_close(&mut first);
    wait_for_close_command(&mut first);
    drop(first);
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_dir(&root).unwrap();
    let mut restored = launch(None, fallback, session_file, notes_file);
    assert_root(&mut restored, &root);
    restored.get_by_label("missing.md");
    restored.get_by_label("重试读取");
    assert!(restored.query_by_label("保存").is_none());
    assert!(!root.exists());
    assert!(!file.exists());
    std::fs::create_dir(&root).unwrap();
    std::fs::write(&file, "# Returned document\n").unwrap();
    restored.get_by_label("重试读取").click();
    restored.run();
    assert!(crate::navigation_ui_tests::has_document(
        &restored,
        "# Returned document\n"
    ));
    crate::workbench_ui_tests::more_action(&mut restored, "重扫");
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "# Returned document\n"
    );
}

#[test]
fn actual_relaunch_preserves_docked_file_note_and_high_dpi_controls() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("项目资料");
    std::fs::create_dir(&root).unwrap();
    const MARKDOWN: &str = "# 项目资料\n\n- 工作区恢复\n- 原生 Markdown 编辑\n";
    const CODE: &str = "fn main() {\n    println!(\"workspace restored\");\n}\n";
    const NOTE: &str = "项目备注：布局与数据均已恢复。\n";
    let readme = root.join("README.md");
    std::fs::write(&readme, MARKDOWN).unwrap();
    std::fs::write(root.join("build.rs"), CODE).unwrap();
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(root.clone()),
        root.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    open_file(&mut first, "README.md", MARKDOWN);
    crate::workbench_ui_tests::more_action(&mut first, "备注");
    replace_document(&mut first, NOTE);
    open_file(&mut first, "build.rs", CODE);
    crate::workbench_ui_tests::set_interface_scale(&mut first, "125%");
    let map_tab_bottom = first.get_by_label("思维导图").rect().bottom();
    let map_clip = first
        .output()
        .shapes
        .iter()
        .find_map(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == "项目资料" && text.visual_bounding_rect().top() >= map_tab_bottom)
                .then_some(shape.clip_rect)
        })
        .expect("actual painted map clip");
    crate::workspace_ui_tests::drag(
        &mut first,
        "备注 · README.md",
        egui::pos2(map_clip.center().x, map_clip.bottom() - 12.0),
    );
    first.get_by_label("build.rs").click();
    first.run();
    let note_tab = first.get_by_label("备注 · README.md").rect();
    assert!(note_tab.top() > first.get_by_label("思维导图").rect().bottom() + 20.0);
    let code_tab = first.get_by_label("build.rs").rect();
    std::thread::sleep(std::time::Duration::from_millis(650));
    first.step();
    assert_eq!(
        Notes::from_file(notes_file.clone()).get(&readme),
        Some(NOTE)
    );
    assert_eq!(std::fs::read_to_string(&readme).unwrap(), MARKDOWN);
    drop(first);

    let mut restored = launch(None, root, session_file, notes_file);
    assert!(crate::navigation_ui_tests::has_document(&restored, NOTE));
    assert!(crate::navigation_ui_tests::has_document(&restored, CODE));
    assert!(
        (restored.get_by_label("备注 · README.md").rect().top() - note_tab.top()).abs() < 2.0,
        "note before={note_tab:?}; restored={:?}; viewport={:?}",
        restored.get_by_label("备注 · README.md").rect(),
        restored.ctx.content_rect()
    );
    assert!((restored.get_by_label("build.rs").rect().left() - code_tab.left()).abs() < 2.0);
    assert_painted(&restored, "界面 125%");
    crate::workspace_ui_tests::capture(&mut restored, "session-restored-workspace");
    restored
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(2.0);
    restored.set_size(vec2(800.0, 600.0));
    restored.run();
    let viewport = restored.ctx.content_rect();
    for control in ["设置", "保存", "查找"] {
        let mut found = false;
        for node in restored.get_all_by_label(control) {
            found = true;
            assert!(
                viewport.contains_rect(node.rect()),
                "{control} remains reachable in every narrow, high-DPI restored pane"
            );
        }
        assert!(found, "expected restored control: {control}");
    }
    crate::workspace_ui_tests::capture(&mut restored, "session-restored-narrow-2x");
    restored
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(1.0);
    restored.set_size(vec2(1400.0, 880.0) / restored.ctx.zoom_factor());
    restored.run();
    restored.get_by_label("设置").click();
    restored.run();
    restored.get_by_label("亮色").click();
    restored.run();
    restored.get_by_label("关闭设置").click();
    restored.run();
    crate::workspace_ui_tests::capture(&mut restored, "workbench-light-overview");
}

#[test]
fn relative_directory_input_checkpoints_an_absolute_workspace_identity() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let previous = directory.path().join("previous");
    let requested = directory.path().join("requested");
    std::fs::create_dir(&previous).unwrap();
    std::fs::create_dir(&requested).unwrap();
    std::fs::write(
        requested.join("relative.md"),
        "# Cwd-independent document\n",
    )
    .unwrap();
    let relative = PathBuf::from(directory.path().file_name().unwrap()).join("requested");
    let session_file = directory.path().join("session.json");
    let notes_file = directory.path().join("notes.json");
    let mut first = launch(
        Some(previous.clone()),
        previous.clone(),
        session_file.clone(),
        notes_file.clone(),
    );
    first.get_by_label("打开").click();
    first.run();
    first
        .query(
            egui_kittest::kittest::By::new()
                .role(egui::Role::TextInput)
                .value(previous.to_str().unwrap()),
        )
        .expect("the actual project directory input")
        .click();
    first.run();
    first.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    first.event(egui::Event::Text(relative.to_str().unwrap().to_owned()));
    first.key_press(egui::Key::Enter);
    first.run();
    open_file(&mut first, "relative.md", "# Cwd-independent document\n");
    request_close(&mut first);
    wait_for_close_command(&mut first);
    let state = SessionStore::new(session_file.clone())
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(
        state.root, requested,
        "a persisted root must not depend on the next launch cwd"
    );
    drop(first);
    let mut restored = launch(None, previous, session_file, notes_file);
    assert_root(&mut restored, &requested);
    assert!(crate::navigation_ui_tests::has_document(
        &restored,
        "# Cwd-independent document\n"
    ));
}

#[test]
fn cancelling_multi_document_exit_reverses_provisional_discard_without_losing_buffers() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let alpha = root.join("alpha.md");
    let beta = root.join("beta.md");
    std::fs::write(&alpha, "# Original A\n").unwrap();
    std::fs::write(&beta, "# Original B\n").unwrap();
    let mut app = launch(
        Some(root.clone()),
        root,
        directory.path().join("session.json"),
        directory.path().join("notes.json"),
    );
    open_file(&mut app, "alpha.md", "# Original A\n");
    replace_document(&mut app, "# Unsaved A\n");
    open_file(&mut app, "beta.md", "# Original B\n");
    replace_document(&mut app, "# Unsaved B\n");
    request_close(&mut app);
    app.get_by_label("放弃更改").click();
    app.run();
    app.get_by_label("取消").click();
    app.run();
    app.get_by_label("alpha.md").click();
    app.run();
    assert!(crate::navigation_ui_tests::has_document(
        &app,
        "# Unsaved A\n"
    ));
    app.get_by_label("beta.md").click();
    app.run();
    assert!(crate::navigation_ui_tests::has_document(
        &app,
        "# Unsaved B\n"
    ));
    assert_eq!(std::fs::read_to_string(alpha).unwrap(), "# Original A\n");
    assert_eq!(std::fs::read_to_string(beta).unwrap(), "# Original B\n");
}

#[test]
fn lazily_restored_documents_and_read_retries_join_an_ongoing_window_close() {
    let _guard = crate::ui_test_support::rendering_guard();
    for missing_before_restore in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let alpha = root.join("alpha.md");
        let beta = root.join("beta.md");
        std::fs::write(&alpha, "# Alpha\n").unwrap();
        std::fs::write(&beta, "# Beta\n").unwrap();
        let session_file = directory.path().join("session.json");
        let notes_file = directory.path().join("notes.json");
        let mut first = launch(
            Some(root.clone()),
            root.clone(),
            session_file.clone(),
            notes_file.clone(),
        );
        open_file(&mut first, "alpha.md", "# Alpha\n");
        open_file(&mut first, "beta.md", "# Beta\n");
        let map_tab = first.get_by_label("思维导图").rect();
        crate::workspace_ui_tests::drag(
            &mut first,
            "beta.md",
            map_tab.right_center() + vec2(8.0, 0.0),
        );
        first.get_by_label("思维导图").click();
        first.run();
        assert!(crate::navigation_ui_tests::has_document(
            &first,
            "# Alpha\n"
        ));
        assert!(!crate::navigation_ui_tests::has_document(
            &first, "# Beta\n"
        ));
        request_close(&mut first);
        wait_for_close_command(&mut first);
        drop(first);
        if missing_before_restore {
            std::fs::remove_file(&beta).unwrap();
        }

        let mut restored = launch(None, root, session_file, notes_file);
        assert!(!crate::navigation_ui_tests::has_document(
            &restored, "# Beta\n"
        ));
        replace_document(&mut restored, "# Saved after lazy activation\n");
        request_close(&mut restored);
        restored.get_by_label("beta.md").click();
        restored.run();
        if missing_before_restore {
            restored.get_by_label("重试读取");
            std::fs::write(&beta, "# Beta\n").unwrap();
            restored.get_by_label("重试读取").click();
            restored.run();
        }
        assert!(crate::navigation_ui_tests::has_document(
            &restored, "# Beta\n"
        ));
        restored.get_by_label("保存并关闭").click();
        wait_for_close_command(&mut restored);
        assert_eq!(
            std::fs::read_to_string(alpha).unwrap(),
            "# Saved after lazy activation\n"
        );
        assert_eq!(std::fs::read_to_string(beta).unwrap(), "# Beta\n");
    }
}

fn click_document_action(harness: &mut Harness<'_, App>, content: &str, label: &str) {
    let editor = harness
        .query(
            egui_kittest::kittest::By::new()
                .label("文档内容")
                .value(content),
        )
        .expect("visible target document")
        .rect();
    harness
        .get_all_by_label(label)
        .find(|node| {
            let x = node.rect().center().x;
            editor.left() <= x && x <= editor.right()
        })
        .expect("action in the target document pane")
        .click();
    harness.step();
}

fn provisionally_discarded_split_fixture() -> (tempfile::TempDir, Harness<'static, App>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("alpha.md"), "# Original A\n").unwrap();
    std::fs::write(root.join("beta.md"), "# Original B\n").unwrap();
    let mut app = launch(
        Some(root.clone()),
        root,
        directory.path().join("session.json"),
        directory.path().join("notes.json"),
    );
    open_file(&mut app, "alpha.md", "# Original A\n");
    replace_document(&mut app, "# Draft A\n");
    open_file(&mut app, "beta.md", "# Original B\n");
    replace_document(&mut app, "# Draft B\n");
    let map = app.get_by_label("思维导图").rect();
    crate::workspace_ui_tests::drag(&mut app, "alpha.md", map.right_center() + vec2(8.0, 0.0));
    request_close(&mut app);
    click_document_action(&mut app, "# Draft A\n", "放弃更改");
    app.run(); // A provisional choice must settle while the other pane awaits confirmation.
    assert_painted(&app, "已选择放弃；再次编辑或保存可撤销");
    (directory, app)
}

#[test]
fn save_and_close_after_provisional_discard_honors_the_new_save_command() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut app) = provisionally_discarded_split_fixture();
    click_document_action(&mut app, "# Draft A\n", "保存并关闭");
    click_document_action(&mut app, "# Draft B\n", "保存并关闭");
    wait_for_close_command(&mut app);
    assert_eq!(
        std::fs::read_to_string(directory.path().join("project/alpha.md")).unwrap(),
        "# Draft A\n"
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("project/beta.md")).unwrap(),
        "# Draft B\n"
    );
}

#[test]
fn save_button_and_shortcut_revoke_provisional_discard() {
    let _guard = crate::ui_test_support::rendering_guard();
    for shortcut in [false, true] {
        let (directory, mut app) = provisionally_discarded_split_fixture();
        if shortcut {
            app.query(
                egui_kittest::kittest::By::new()
                    .label("文档内容")
                    .value("# Draft A\n"),
            )
            .unwrap()
            .click();
            app.run();
            app.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
            app.step();
        } else {
            click_document_action(&mut app, "# Draft A\n", "保存");
        }
        click_document_action(&mut app, "# Draft B\n", "保存并关闭");
        wait_for_close_command(&mut app);
        assert_eq!(
            std::fs::read_to_string(directory.path().join("project/alpha.md")).unwrap(),
            "# Draft A\n"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join("project/beta.md")).unwrap(),
            "# Draft B\n"
        );
    }
}

#[test]
fn editing_and_replace_revoke_provisional_discard_and_require_confirmation() {
    let _guard = crate::ui_test_support::rendering_guard();
    for replace_all in [false, true] {
        let (directory, mut app) = provisionally_discarded_split_fixture();
        let expected = if replace_all {
            click_document_action(&mut app, "# Draft A\n", "查找");
            app.run();
            app.get_by_label("查找（区分大小写）").click();
            app.event(egui::Event::Text("Draft".to_owned()));
            app.run();
            app.get_by_label("替换").click();
            app.run();
            app.get_by_label("替换为").click();
            app.event(egui::Event::Text("Revised".to_owned()));
            app.run();
            app.get_by_label("全部替换").click();
            app.run();
            "# Revised A\n"
        } else {
            app.query(
                egui_kittest::kittest::By::new()
                    .label("文档内容")
                    .value("# Draft A\n"),
            )
            .unwrap()
            .click();
            app.run();
            app.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            app.event(egui::Event::Text("# Edited A\n".to_owned()));
            app.run();
            "# Edited A\n"
        };
        assert!(crate::navigation_ui_tests::has_document(&app, expected));
        click_document_action(&mut app, "# Draft B\n", "保存并关闭");
        app.step();
        assert_eq!(
            std::fs::read_to_string(directory.path().join("project/beta.md")).unwrap(),
            "# Draft B\n"
        );
        assert_eq!(
            std::fs::read_to_string(directory.path().join("project/alpha.md")).unwrap(),
            "# Original A\n"
        );
        assert!(crate::navigation_ui_tests::has_document(&app, expected));
        assert!(
            !app.output()
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .unwrap()
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Close)),
            "a newer edit must veto an older discard decision"
        );
        click_document_action(&mut app, expected, "保存并关闭");
        wait_for_close_command(&mut app);
        assert_eq!(
            std::fs::read_to_string(directory.path().join("project/alpha.md")).unwrap(),
            expected
        );
    }
}

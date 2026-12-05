use std::path::Path;

use eframe::egui::{self, Key, Modifiers, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

use crate::{App, notes::Notes};

fn open_root(harness: &mut Harness<'_, App>, path: &Path) {
    harness.get_by_label("打开").click();
    harness.run();
    harness.get_by_label("文件夹路径").click();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(path.display().to_string()));
    harness.get_by_label("打开文件夹").click();
    harness.run();
    assert!(harness.query_by_label("文件夹路径").is_none());
}

fn current(harness: &Harness<'_, App>, name: &str) {
    assert!(
        harness
            .get_by_role_and_label(egui::Role::Button, name)
            .accesskit_node()
            .is_disabled(),
        "current breadcrumb: {name}"
    );
}

#[test]
fn history_branches_breadcrumbs_and_missing_back_target_keep_current_workspace() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = crate::navigation_ui_tests::fixture_with_picker(
        |root| {
            for name in ["甲目录", "乙目录", "丙目录"] {
                std::fs::create_dir(root.join(name)).unwrap();
            }
        },
        crate::quick_open::QuickOpen::default(),
    );
    let root = directory.path().join("workspace");
    assert!(harness.get_by_label("后退").accesskit_node().is_disabled());
    assert!(harness.get_by_label("前进").accesskit_node().is_disabled());
    open_root(&mut harness, &root.join("甲目录"));
    open_root(&mut harness, &root.join("乙目录"));
    harness.get_by_label("后退").click();
    harness.run();
    current(&harness, "甲目录");
    harness.get_by_label("前进").click();
    harness.run();
    current(&harness, "乙目录");
    harness.get_by_label("后退").click();
    harness.run();
    open_root(&mut harness, &root.join("丙目录"));
    current(&harness, "丙目录");
    assert!(harness.get_by_label("前进").accesskit_node().is_disabled());
    std::fs::remove_dir(root.join("甲目录")).unwrap();
    harness.get_by_label("后退").click();
    harness.run();
    current(&harness, "丙目录");
    assert!(harness.get_by_label("前进").accesskit_node().is_disabled());
    assert!(
        harness
            .output()
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text().contains("甲目录")))
    );
    harness
        .get_by_role_and_label(egui::Role::Button, "workspace")
        .click();
    harness.run();
    current(&harness, "workspace");
    harness.get_by_label("后退").click();
    harness.run();
    current(&harness, "丙目录");
    crate::workspace_ui_tests::capture(&mut harness, "p0-navigation-history");
}

#[test]
fn narrow_two_x_zoom_keeps_navigation_and_reassociation_close_accessible() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory
        .path()
        .join("项目资料长目录")
        .join("第二层包含空格 的目录")
        .join("第三层工作目录");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("资料.md"), "# 资料\n").unwrap();
    let notes = directory.path().join("notes.json");
    let mut harness = Harness::builder()
        .with_size(vec2(620.0, 400.0))
        .with_pixels_per_point(2.0)
        .with_context_setup(|ctx| {
            crate::fonts::install(ctx);
            ctx.set_zoom_factor(2.0);
        })
        .build_eframe(move |_| {
            let mut app = App::new(root);
            app.notes = Notes::from_file(notes);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    harness.run();
    assert!(
        harness
            .output()
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text() == "资料.md"
            && text.visual_bounding_rect().height() >= 8.0
            && shape.clip_rect.contains_rect(text.visual_bounding_rect()))),
        "initial fit must keep the file name readable in a narrow high-DPI map"
    );
    for label in ["打开", "快速打开", "更多", "设置", "后退", "前进"] {
        let rect = harness.get_by_label(label).rect();
        assert!(
            harness.ctx.content_rect().contains_rect(rect),
            "{label} remains reachable"
        );
    }
    let back = harness.get_by_label("后退").rect();
    let forward = harness.get_by_label("前进").rect();
    assert!(!back.intersects(forward));
    crate::workspace_ui_tests::capture(&mut harness, "p0-navigation-narrow-2x");
    harness.get_by_label("更多").click();
    harness.run();
    harness.get_by_label("重新关联文件…").click();
    harness.run();
    let close = harness.get_by_label("关闭关联").rect();
    assert!(harness.ctx.content_rect().contains_rect(close));
    crate::workspace_ui_tests::capture(&mut harness, "p0-reassociation-narrow-2x");
    harness.get_by_label("关闭关联").click();
    harness.run();
    assert!(harness.query_by_label("关闭关联").is_none());
}

#[cfg(unix)]
#[test]
fn unreadable_directory_does_not_change_the_root_or_discard_forward_history() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = crate::navigation_ui_tests::fixture_with_picker(
        |root| {
            for name in ["first", "second", "denied"] {
                std::fs::create_dir(root.join(name)).unwrap();
            }
        },
        crate::quick_open::QuickOpen::default(),
    );
    let root = directory.path().join("workspace");
    open_root(&mut harness, &root.join("first"));
    open_root(&mut harness, &root.join("second"));
    harness.get_by_label("后退").click();
    harness.run();
    let denied = root.join("denied");
    struct Restore(std::path::PathBuf, std::fs::Permissions);
    impl Drop for Restore {
        fn drop(&mut self) {
            std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
        }
    }
    let _restore = Restore(
        denied.clone(),
        std::fs::metadata(&denied).unwrap().permissions(),
    );
    std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&denied).is_ok() {
        eprintln!(
            "privileged process bypasses directory permissions; permission case not applicable"
        );
        return;
    }
    harness.get_by_label("打开").click();
    harness.run();
    harness.get_by_label("文件夹路径").click();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(denied.display().to_string()));
    harness.get_by_label("打开文件夹").click();
    harness.run();
    assert!(
        harness.query_by_label("文件夹路径").is_some(),
        "unreadable destination must report failure"
    );
    harness.get_by_label("取消打开").click();
    harness.run();
    current(&harness, "first");
    assert!(!harness.get_by_label("前进").accesskit_node().is_disabled());
    harness.get_by_label("前进").click();
    harness.run();
    current(&harness, "second");
}

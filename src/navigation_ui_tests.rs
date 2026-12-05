//! User navigation through the real application, not tree or queue internals.
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, vec2};
use egui_kittest::{
    Harness,
    kittest::{By, Queryable},
};
use tempfile::TempDir;

use crate::{App, notes::Notes};

pub(super) const TARGET: &str = "# 目标文档\n";

pub(super) fn fixture() -> (TempDir, Harness<'static, App>) {
    fixture_with_files(|root| {
        std::fs::write(root.join("alpha.md"), "# Alpha\n").unwrap();
        std::fs::write(root.join("目标.md"), TARGET).unwrap();
    })
}

fn fixture_with_files(setup: impl FnOnce(&std::path::Path)) -> (TempDir, Harness<'static, App>) {
    fixture_with_picker(setup, crate::quick_open::QuickOpen::default())
}

pub(super) fn fixture_with_picker(
    setup: impl FnOnce(&std::path::Path),
    picker: crate::quick_open::QuickOpen,
) -> (TempDir, Harness<'static, App>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    setup(&root);
    let notes_file = directory.path().join("notes.json");
    let mut harness = Harness::builder()
        .with_size(vec2(1000.0, 720.0))
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(60)
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |_| {
            let mut app = App::new(root.clone());
            app.quick_open = picker;
            app.notes = Notes::from_file(notes_file);
            app.watch_on = false;
            app.watcher = None;
            app
        });
    harness.run();
    (directory, harness)
}

pub(super) fn wait_until(
    harness: &mut Harness<'_, App>,
    description: &str,
    ready: impl Fn(&Harness<'_, App>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        harness.step();
        if ready(harness) {
            return;
        }
        if Instant::now() >= deadline {
            crate::workspace_ui_tests::capture(harness, "navigation-timeout");
            panic!(
                "timed out waiting for {description}; query={:?}; documents={:?}",
                harness.query_by_label("搜索工作区文件"),
                harness.get_all_by_label("文档内容").collect::<Vec<_>>()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn has_document(harness: &Harness<'_, App>, text: &str) -> bool {
    harness
        .query(
            egui_kittest::kittest::By::new()
                .label("文档内容")
                .value(text),
        )
        .is_some()
}

#[test]
fn quick_open_keyboard_query_opens_the_actual_chinese_file() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.get_by_label("搜索工作区文件");
    harness.event(egui::Event::Text("目标".to_owned()));
    wait_until(&mut harness, "matching file result", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "目标.md")
            .is_some()
    });
    harness.key_press(Key::Enter);
    wait_until(&mut harness, "opened document", |harness| {
        harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, TARGET)
    });
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/目标.md")).unwrap(),
        TARGET,
    );
}

#[test]
fn search_reveals_a_deep_omitted_node_and_its_note_targets_that_file() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    const DOCUMENT: &str = "# 深层目标\n";
    const NOTE: &str = "该备注属于搜索定位的深层文件\n";
    let budget = crate::tree::ScanOpts::default().max_children;
    let (directory, mut harness) = fixture_with_files(|root| {
        for index in 0..budget {
            std::fs::create_dir(root.join(format!("aa-{index:03}"))).unwrap();
        }
        let parent = root.join("zz-target").join("子目录");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::write(parent.join("深层目标.md"), DOCUMENT).unwrap();
    });
    let relative = "zz-target/子目录/深层目标.md";
    let target = directory
        .path()
        .join("workspace")
        .join("zz-target")
        .join("子目录")
        .join("深层目标.md");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text(
        relative.replace('/', std::path::MAIN_SEPARATOR_STR),
    ));
    wait_until(&mut harness, "deep file result", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, relative)
            .is_some()
    });
    crate::workspace_ui_tests::capture(&mut harness, "navigation-picker");
    harness.key_press(Key::Enter);
    wait_until(&mut harness, "deep document", |harness| {
        harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, DOCUMENT)
    });
    let filename = crate::workspace_ui_tests::painted_filename(&harness, "深层目标.md");
    assert!(
        filename.height() >= 10.0,
        "located filename must remain readable"
    );
    crate::workspace_ui_tests::capture(&mut harness, "navigation-deep");
    crate::workbench_ui_tests::more_action(&mut harness, "备注");
    wait_until(&mut harness, "selected file note", |harness| {
        has_document(harness, "")
    });
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(NOTE.to_owned()));
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    let notes_file = directory.path().join("notes.json");
    wait_until(&mut harness, "selected note persisted", |_| {
        std::fs::read_to_string(&notes_file)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|notes| {
                notes
                    .get(target.to_str().unwrap())
                    .and_then(serde_json::Value::as_str)
                    == Some(NOTE)
            })
    });
    assert_eq!(std::fs::read_to_string(target).unwrap(), DOCUMENT);
}

fn open_result(harness: &mut Harness<'_, App>, query: &str, result: &str, body: &str) {
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text(query.to_owned()));
    wait_until(
        harness,
        "focused query and selected file result",
        |harness| {
            // Background document tabs share the result's button role and label.
            harness
                .query_by_role(egui::Role::Dialog)
                .is_some_and(|dialog| {
                    dialog
                        .query(
                            By::new()
                                .label("搜索工作区文件")
                                .value(query)
                                .predicate(|node| node.is_focused()),
                        )
                        .is_some()
                        && dialog
                            .query(By::new().role(egui::Role::Button).label(result).predicate(
                                |node| {
                                    !node.is_disabled()
                                        && node.toggled() == Some(egui::accesskit::Toggled::True)
                                },
                            ))
                            .is_some()
                })
        },
    );
    harness.key_press(Key::Enter);
    wait_until(harness, &format!("selected document {result}"), |harness| {
        harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, body)
    });
}

#[test]
fn duplicate_names_stay_distinguishable_and_reopening_preserves_unsaved_text() {
    use crate::file_search::{FileLookup, FileSearch, SearchUpdate};

    let _render_guard = crate::ui_test_support::rendering_guard();
    const EDITED: &str = "# 尚未保存的甲文件\n";
    struct DelayedQueryLookup {
        search: FileSearch,
        polls_remaining: u8,
    }

    impl FileLookup for DelayedQueryLookup {
        fn query(&mut self, text: &str) -> Result<(), String> {
            self.search.query(text)?;
            // Keep existing document tabs visible before fresh results arrive.
            self.polls_remaining = 3;
            Ok(())
        }

        fn reveal(&mut self, path: std::path::PathBuf) -> Result<(), String> {
            self.search.reveal(path)
        }

        fn poll(&mut self) -> Option<SearchUpdate> {
            if self.polls_remaining > 0 {
                self.polls_remaining -= 1;
                None
            } else {
                self.search.poll()
            }
        }
    }

    let (directory, mut harness) = fixture_with_picker(
        |root| {
            for (parent, body) in [("a-甲", "# A\n"), ("b-乙", "# B\n")] {
                let folder = root.join(parent);
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("report.md"), body).unwrap();
            }
        },
        crate::quick_open::QuickOpen::with_lookup_factory(|root, opts, ctx| {
            FileSearch::start(root, opts, ctx).map(|search| {
                Box::new(DelayedQueryLookup {
                    search,
                    polls_remaining: 0,
                }) as Box<dyn FileLookup>
            })
        }),
    );
    open_result(&mut harness, "a-甲/report", "a-甲/report.md", "# A\n");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(EDITED.to_owned()));
    wait_until(&mut harness, "unsaved A buffer", |harness| {
        has_document(harness, EDITED)
    });
    open_result(&mut harness, "b-乙/report", "b-乙/report.md", "# B\n");
    for parent in ["a-甲", "b-乙"] {
        assert!(
            harness.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text() == parent
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
            }),
            "navigation must show the parent context of same-name map nodes"
        );
    }
    for (label, parent) in [("a-甲/report.md", "a-甲"), ("b-乙/report.md", "b-乙")] {
        let tab = harness.get_by_label(label).rect();
        assert!(
            harness.output().shapes.iter().any(|shape| {
                let egui::Shape::Text(text) = &shape.shape else {
                    return false;
                };
                let rect = text.visual_bounding_rect();
                text.galley.text().contains(parent)
                    && text.galley.text().contains("report.md")
                    && tab.intersects(rect)
                    && shape.clip_rect.contains_rect(rect)
            }),
            "file context must be painted, not only exposed to accessibility"
        );
    }
    crate::workspace_ui_tests::capture(&mut harness, "navigation-duplicate-tabs");
    open_result(&mut harness, "a-甲/report", "a-甲/report.md", EDITED);
    // The already-active tab must not stand in for a fresh picker result either.
    open_result(&mut harness, "a-甲/report", "a-甲/report.md", EDITED);
    assert_eq!(harness.query_all_by_label("a-甲/report.md").count(), 1);
    assert_eq!(harness.query_all_by_label("b-乙/report.md").count(), 1);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    wait_until(&mut harness, "existing buffer saved to A", |_| {
        std::fs::read_to_string(directory.path().join("workspace/a-甲/report.md"))
            .is_ok_and(|body| body == EDITED)
    });
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/b-乙/report.md")).unwrap(),
        "# B\n"
    );
}

#[test]
fn no_matches_and_deleted_results_do_not_open_a_file_and_reopening_refreshes_the_index() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text("不可能匹配的文件".to_owned()));
    wait_until(&mut harness, "no matching files", |harness| {
        harness.query_by_label("没有匹配的文件").is_some()
    });
    harness.key_press(Key::Enter);
    harness.step();
    assert!(harness.query_by_label("搜索工作区文件").is_some());
    assert!(harness.query_by_label("文档内容").is_none());
    harness.key_press(Key::Escape);
    harness.step();

    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text("目标".to_owned()));
    wait_until(&mut harness, "target before deletion", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "目标.md")
            .is_some()
    });
    let target = directory.path().join("workspace/目标.md");
    std::fs::remove_file(&target).unwrap();
    harness.key_press(Key::Enter);
    wait_until(&mut harness, "visible deleted-file feedback", |harness| {
        harness.query_by_label("搜索工作区文件").is_some()
            && harness.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text().contains("目标.md")
                    && text.galley.text().contains("不存在")
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
            })
    });
    assert!(harness.query_by_label("文档内容").is_none());
    assert!(!target.exists());
    harness.key_press(Key::Escape);
    harness.step();
    const RECREATED: &str = "# 重建后的目标\n";
    std::fs::write(&target, RECREATED).unwrap();
    open_result(&mut harness, "目标", "目标.md", RECREATED);
    assert_eq!(std::fs::read_to_string(target).unwrap(), RECREATED);
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.md")).unwrap(),
        "# Alpha\n"
    );
}

#[test]
fn quick_open_keeps_the_users_tab_group_and_centers_the_target_when_map_is_shown() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    open_result(&mut harness, "alpha", "alpha.md", "# Alpha\n");
    let map = harness.get_by_label("思维导图").rect();
    crate::workspace_ui_tests::drag(
        &mut harness,
        "alpha.md",
        map.right_center() + vec2(8.0, 0.0),
    );
    let map_tab = harness.get_by_label("思维导图").rect();
    assert!((harness.get_by_label("alpha.md").rect().top() - map_tab.top()).abs() < 2.0);
    open_result(&mut harness, "目标", "目标.md", TARGET);
    let map_tab = harness.get_by_label("思维导图").rect();
    for label in ["alpha.md", "目标.md"] {
        assert!((harness.get_by_label(label).rect().top() - map_tab.top()).abs() < 2.0);
    }
    assert!(
        has_document(&harness, TARGET),
        "document wins when map shares its tab group"
    );
    crate::workspace_ui_tests::capture(&mut harness, "navigation-user-tab-group");
    harness.get_by_label("思维导图").click();
    harness.run();
    let filename = crate::workspace_ui_tests::painted_filename(&harness, "目标.md");
    assert!(filename.height() >= 10.0);
    harness.get_by_label("目标.md").click();
    harness.run();
    assert!(has_document(&harness, TARGET));
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.md")).unwrap(),
        "# Alpha\n"
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/目标.md")).unwrap(),
        TARGET
    );
}

#[test]
fn double_click_enters_directory_but_files_use_context_actions() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture_with_files(|root| {
        std::fs::create_dir(root.join("nested")).unwrap();
        std::fs::write(root.join("nested/inside.md"), "# Inside\n").unwrap();
        std::fs::write(root.join("outside.md"), "# Outside\n").unwrap();
    });
    let node_position = |h: &Harness<'_, App>, label: &str| {
        h.output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == label
                        && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("visible map node")
    };
    let file = node_position(&harness, "outside.md");
    harness.hover_at(file);
    for _ in 0..2 {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: file,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
    }
    harness.run();
    assert!(harness.query_by_label("文档内容").is_none());
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: file,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    harness.run();
    harness.get_by_label("打开原始目录");
    harness.get_by_label("编辑文件…");
    harness.key_press(Key::Escape);
    harness.run();
    // Separate two distinct gestures beyond egui's multi-click interval.
    harness.run_steps(30);
    let folder = node_position(&harness, "nested");
    harness.hover_at(folder);
    for _ in 0..2 {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: folder,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
    }
    wait_until(&mut harness, "directory rendered as root", |h| {
        h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.text() == "inside.md")
        }) && !h.output().shapes.iter().any(|shape| {
            matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.text() == "outside.md")
        })
    });
    harness.get_by_label("打开").click();
    harness.run();
    assert_eq!(
        harness
            .get_by_label("文件夹路径")
            .value()
            .map(std::path::PathBuf::from),
        Some(directory.path().join("workspace").join("nested"))
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/outside.md")).unwrap(),
        "# Outside\n"
    );
}

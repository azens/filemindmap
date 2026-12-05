use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use eframe::egui::{self, Key, Modifiers};
use egui_kittest::kittest::Queryable;

use crate::file_search::{FileLookup, FileMatch, SearchSnapshot, SearchUpdate};
use crate::navigation_ui_tests::{TARGET, fixture, fixture_with_picker, has_document, wait_until};
use crate::quick_open::QuickOpen;
use crate::tree::{self, ScanOpts};

#[derive(Default)]
struct Delivery {
    updates: VecDeque<SearchUpdate>,
    reveal: Option<SearchUpdate>,
}

#[derive(Clone, Default)]
struct LookupControl(Rc<RefCell<Delivery>>);

impl LookupControl {
    fn picker(&self) -> QuickOpen {
        let control = self.clone();
        QuickOpen::with_lookup_factory(move |root, opts, _| {
            Ok(Box::new(ControlledLookup {
                root,
                opts,
                control: control.clone(),
            }))
        })
    }

    fn snapshot(&self, root: &Path, names: &[&str]) {
        self.0
            .borrow_mut()
            .updates
            .push_back(SearchUpdate::Snapshot(SearchSnapshot {
                matches: names
                    .iter()
                    .map(|name| FileMatch {
                        path: root.join(name),
                        relative_path: (*name).to_owned(),
                    })
                    .collect(),
                matched: names.len(),
                indexed: names.len(),
                complete: false,
                skipped: 0,
            }));
    }

    fn release_reveal(&self) {
        let mut delivery = self.0.borrow_mut();
        let reveal = delivery.reveal.take().expect("UI requested a reveal");
        delivery.updates.push_back(reveal);
    }
}

struct ControlledLookup {
    root: PathBuf,
    opts: ScanOpts,
    control: LookupControl,
}

impl FileLookup for ControlledLookup {
    fn query(&mut self, _: &str) -> Result<(), String> {
        // Like FileSearch, a replacement query invalidates pending delivery.
        let mut delivery = self.control.0.borrow_mut();
        delivery.updates.clear();
        delivery.reveal = None;
        Ok(())
    }

    fn reveal(&mut self, path: PathBuf) -> Result<(), String> {
        let plan = tree::prepare_reveal(&self.root, &path, self.opts, || false);
        self.control.0.borrow_mut().reveal = Some(SearchUpdate::Opened(plan));
        Ok(())
    }

    fn poll(&mut self) -> Option<SearchUpdate> {
        self.control.0.borrow_mut().updates.pop_front()
    }
}

fn ordering_fixture(
    control: &LookupControl,
) -> (
    tempfile::TempDir,
    egui_kittest::Harness<'static, crate::App>,
) {
    fixture_with_picker(
        |root| {
            for name in ["A", "B", "C"] {
                std::fs::write(root.join(format!("{name}.md")), format!("# {name}\n")).unwrap();
            }
        },
        control.picker(),
    )
}

#[test]
fn explicit_selection_survives_a_streaming_result_insert() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let control = LookupControl::default();
    let (directory, mut harness) = ordering_fixture(&control);
    let root = directory.path().join("workspace");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    control.snapshot(&root, &["B.md", "C.md"]);
    harness.step();
    harness.get_by_role_and_label(egui::Role::Button, "C.md");
    harness.key_press(Key::ArrowDown);
    harness.step();
    control.snapshot(&root, &["A.md", "B.md", "C.md"]);
    harness.step();
    harness.get_by_role_and_label(egui::Role::Button, "A.md");
    harness.key_press(Key::Enter);
    harness.step();
    control.release_reveal();
    harness.step();
    harness.step();
    assert!(
        has_document(&harness, "# C\n"),
        "Enter must open the explicitly selected C, not B"
    );
    assert!(harness.query_by_label("搜索工作区文件").is_none());
    assert_eq!(std::fs::read_to_string(root.join("C.md")).unwrap(), "# C\n");
}

#[test]
fn current_frame_query_replacement_supersedes_a_ready_open() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let control = LookupControl::default();
    let (directory, mut harness) = ordering_fixture(&control);
    let root = directory.path().join("workspace");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    control.snapshot(&root, &["A.md"]);
    harness.step();
    harness.key_press(Key::Enter);
    harness.step();
    harness.get_by_label("正在打开…");

    harness.event(egui::Event::Text("B".to_owned()));
    control.release_reveal();
    harness.step();
    assert!(
        harness
            .query(
                egui_kittest::kittest::By::new()
                    .label("搜索工作区文件")
                    .value("B")
            )
            .is_some(),
        "the current-frame replacement query must beat A's ready success"
    );
    assert!(!has_document(&harness, "# A\n"));
    control.snapshot(&root, &["B.md"]);
    harness.step();
    harness.get_by_role_and_label(egui::Role::Button, "B.md");
    harness.key_press(Key::Enter);
    harness.step();
    control.release_reveal();
    harness.step();
    harness.step();
    assert!(has_document(&harness, "# B\n"));
    assert!(harness.query_by_label("搜索工作区文件").is_none());
    assert_eq!(std::fs::read_to_string(root.join("A.md")).unwrap(), "# A\n");
    assert_eq!(std::fs::read_to_string(root.join("B.md")).unwrap(), "# B\n");
}

#[test]
fn disappearing_explicit_selection_requires_visible_reselection() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let control = LookupControl::default();
    let (directory, mut harness) = ordering_fixture(&control);
    let root = directory.path().join("workspace");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    control.snapshot(&root, &["B.md", "C.md"]);
    harness.step();
    harness.key_press(Key::ArrowDown);
    harness.step();
    control.snapshot(&root, &["A.md", "B.md"]);
    harness.step();
    harness.key_press(Key::Enter);
    harness.step();
    assert!(harness.query_by_label("搜索工作区文件").is_some());
    assert!(harness.query_by_label("文档内容").is_none());
    assert!(harness.query_by_label("正在打开…").is_none());
    assert!(
        harness
            .query_by_label("所选文件已不在结果中，请重新选择")
            .is_some(),
        "a disappeared explicit selection needs visible reselection feedback"
    );

    harness.key_press(Key::ArrowDown);
    harness.step();
    assert!(
        harness
            .query_by_label("所选文件已不在结果中，请重新选择")
            .is_none()
    );
    harness.key_press(Key::Enter);
    harness.step();
    control.release_reveal();
    harness.step();
    harness.step();
    assert!(has_document(&harness, "# A\n"));
    assert!(harness.query_by_label("搜索工作区文件").is_none());
    assert_eq!(std::fs::read_to_string(root.join("A.md")).unwrap(), "# A\n");
}

#[test]
fn untouched_selection_follows_the_best_streaming_result() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let control = LookupControl::default();
    let (directory, mut harness) = ordering_fixture(&control);
    let root = directory.path().join("workspace");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    control.snapshot(&root, &["B.md", "C.md"]);
    harness.step();
    harness.get_by_role_and_label(egui::Role::Button, "B.md");
    control.snapshot(&root, &["A.md", "B.md", "C.md"]);
    harness.step();
    harness.get_by_role_and_label(egui::Role::Button, "A.md");
    harness.key_press(Key::Enter);
    harness.step();
    control.release_reveal();
    harness.step();
    harness.step();
    assert!(has_document(&harness, "# A\n"));
    assert!(harness.query_by_label("搜索工作区文件").is_none());
    assert_eq!(std::fs::read_to_string(root.join("A.md")).unwrap(), "# A\n");
}

#[test]
fn toolbar_picker_arrow_down_opens_the_second_real_file() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    harness.get_by_label("快速打开").click();
    wait_until(&mut harness, "both empty-query results", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "alpha.md")
            .is_some()
            && harness
                .query_by_role_and_label(egui::Role::Button, "目标.md")
                .is_some()
    });
    harness.key_press(Key::ArrowDown);
    harness.step();
    harness.key_press(Key::Enter);
    wait_until(&mut harness, "second real document", |harness| {
        harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, TARGET)
    });
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/目标.md")).unwrap(),
        TARGET
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.md")).unwrap(),
        "# Alpha\n"
    );
}

#[test]
fn opening_then_cancelling_restores_the_actual_document_keyboard_focus() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    wait_until(&mut harness, "alpha result", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "alpha.md")
            .is_some()
    });
    harness.key_press(Key::Enter);
    wait_until(&mut harness, "opened Alpha", |harness| {
        harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, "# Alpha\n")
    });
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("# Keyboard edit\n".to_owned()));
    wait_until(
        &mut harness,
        "keyboard edit without clicking editor",
        |harness| has_document(harness, "# Keyboard edit\n"),
    );
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text("目标".to_owned()));
    wait_until(&mut harness, "Chinese query result", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "目标.md")
            .is_some()
    });
    harness.key_press(Key::Escape);
    wait_until(&mut harness, "closed picker", |harness| {
        harness.query_by_label("搜索工作区文件").is_none()
    });
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text("# Saved after cancel\n".to_owned()));
    wait_until(
        &mut harness,
        "editing resumed after cancellation",
        |harness| has_document(harness, "# Saved after cancel\n"),
    );
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    wait_until(&mut harness, "Alpha saved to its actual file", |_| {
        std::fs::read_to_string(directory.path().join("workspace/alpha.md"))
            .is_ok_and(|text| text == "# Saved after cancel\n")
    });
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/目标.md")).unwrap(),
        TARGET
    );
}

#[test]
fn ime_navigation_and_commit_enter_do_not_open_a_file() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    wait_until(&mut harness, "empty-query file results", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "alpha.md")
            .is_some()
            && harness
                .query_by_role_and_label(egui::Role::Button, "目标.md")
                .is_some()
    });
    harness.event(egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "目标".to_owned(),
        active_range_chars: Some(0..2),
    }));
    wait_until(&mut harness, "composing Chinese match", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "目标.md")
            .is_some()
            && harness
                .query_by_role_and_label(egui::Role::Button, "alpha.md")
                .is_none()
    });
    for key in [
        Key::ArrowDown,
        Key::ArrowUp,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::Enter,
        Key::Escape,
    ] {
        harness.key_press(key);
        harness.step();
        assert!(
            harness.query_by_label("搜索工作区文件").is_some(),
            "IME {key:?} closed picker"
        );
        assert!(
            !has_document(&harness, TARGET),
            "IME {key:?} opened a document"
        );
    }
    harness.input_mut().events.extend([
        egui::Event::Ime(egui::ImeEvent::Commit("目标".to_owned())),
        egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    harness.step();
    assert!(
        harness.query_by_label("搜索工作区文件").is_some(),
        "commit Enter closed picker"
    );
    assert!(
        !has_document(&harness, TARGET),
        "commit Enter opened a document"
    );
    assert!(
        harness
            .query(
                egui_kittest::kittest::By::new()
                    .label("搜索工作区文件")
                    .value("目标")
            )
            .is_some(),
        "committed query differs: {:?}",
        harness.get_by_label("搜索工作区文件")
    );
    harness.key_press(Key::Enter);
    wait_until(
        &mut harness,
        "deliberate Enter after composition",
        |harness| {
            harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, TARGET)
        },
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/目标.md")).unwrap(),
        TARGET
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.md")).unwrap(),
        "# Alpha\n"
    );
}

#[test]
fn mouse_wheel_reaches_and_opens_a_later_result_in_a_large_workspace() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    let root = directory.path().join("workspace");
    for index in 0..120 {
        std::fs::write(
            root.join(format!("scroll-{index:03}.md")),
            format!("# Scroll {index}\n"),
        )
        .unwrap();
    }
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text("scroll-".to_owned()));
    wait_until(&mut harness, "large-workspace search results", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "scroll-000.md")
            .is_some()
    });
    harness
        .get_by_role_and_label(egui::Role::Button, "scroll-000.md")
        .hover();
    harness.step();
    let mut reached = false;
    for _ in 0..16 {
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -250.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        harness.step();
        // A following repaint must not snap the scroll position back to row zero.
        harness.step();
        let top = harness.get_by_label("搜索工作区文件").rect().bottom();
        let bottom = harness
            .get_by_role_and_label(egui::Role::Button, "取消")
            .rect()
            .top();
        reached = harness
            .query_by_role_and_label(egui::Role::Button, "scroll-099.md")
            .is_some_and(|node| {
                let rect = node.rect();
                rect.top() > top && rect.bottom() < bottom
            });
        if reached {
            break;
        }
    }
    assert!(
        reached,
        "mouse wheel never reached the later visible result"
    );
    harness
        .get_by_role_and_label(egui::Role::Button, "scroll-099.md")
        .click();
    wait_until(&mut harness, "mouse-selected actual document", |harness| {
        harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, "# Scroll 99\n")
    });
    assert_eq!(
        std::fs::read_to_string(root.join("scroll-099.md")).unwrap(),
        "# Scroll 99\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("alpha.md")).unwrap(),
        "# Alpha\n"
    );
}

#[test]
fn disabling_ime_restores_picker_escape_and_file_navigation() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    wait_until(&mut harness, "initial file results", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "alpha.md")
            .is_some()
    });
    harness.event(egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "目标".to_owned(),
        active_range_chars: Some(0..2),
    }));
    harness.step();
    harness.key_press(Key::Escape);
    harness.step();
    assert!(harness.query_by_label("搜索工作区文件").is_some());
    #[expect(
        deprecated,
        reason = "Exercise shutdown events still sent by legacy IME integrations."
    )]
    let disabled = egui::Event::Ime(egui::ImeEvent::Disabled);
    harness.event(disabled.clone());
    harness.step();
    harness.key_press(Key::Escape);
    wait_until(&mut harness, "Escape after IME shutdown", |harness| {
        harness.query_by_label("搜索工作区文件").is_none()
    });

    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    wait_until(&mut harness, "fresh file results", |harness| {
        harness
            .query_by_role_and_label(egui::Role::Button, "alpha.md")
            .is_some()
    });
    harness.event(egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "a".to_owned(),
        active_range_chars: Some(0..1),
    }));
    harness.step();
    harness.event(disabled);
    harness.step();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.key_press(Key::Backspace);
    wait_until(
        &mut harness,
        "cleared query after IME shutdown",
        |harness| {
            harness
                .query_by_role_and_label(egui::Role::Button, "alpha.md")
                .is_some()
                && harness
                    .query_by_role_and_label(egui::Role::Button, "目标.md")
                    .is_some()
        },
    );
    harness.key_press(Key::ArrowDown);
    harness.step();
    harness.key_press(Key::Enter);
    wait_until(
        &mut harness,
        "file navigation after IME shutdown",
        |harness| {
            harness.query_by_label("搜索工作区文件").is_none() && has_document(harness, TARGET)
        },
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/目标.md")).unwrap(),
        TARGET
    );
    assert_eq!(
        std::fs::read_to_string(directory.path().join("workspace/alpha.md")).unwrap(),
        "# Alpha\n"
    );
}

#[test]
fn reopening_immediately_after_success_keeps_focus_on_the_new_query() {
    let _render_guard = crate::ui_test_support::rendering_guard();
    let control = LookupControl::default();
    let (directory, mut harness) = ordering_fixture(&control);
    harness
        .ctx
        .options_mut(|options| options.max_passes = 1.try_into().unwrap());
    let root = directory.path().join("workspace");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    control.snapshot(&root, &["A.md"]);
    harness.step();
    harness.key_press(Key::Enter);
    harness.step();
    control.release_reveal();
    wait_until(&mut harness, "first ready document", |harness| {
        has_document(harness, "# A\n") && harness.query_by_label("搜索工作区文件").is_none()
    });

    harness.key_press_modifiers(Modifiers::COMMAND, Key::P);
    harness.step();
    harness.event(egui::Event::Text("B".to_owned()));
    harness.step();
    assert!(
        harness
            .query(
                egui_kittest::kittest::By::new()
                    .label("搜索工作区文件")
                    .value("B")
            )
            .is_some(),
        "a previous document must not steal focus from the new picker"
    );
    control.snapshot(&root, &["B.md"]);
    harness.step();
    harness.key_press(Key::Enter);
    harness.step();
    control.release_reveal();
    harness.step();
    harness.step();
    assert!(has_document(&harness, "# B\n"));
    assert_eq!(std::fs::read_to_string(root.join("A.md")).unwrap(), "# A\n");
    assert_eq!(std::fs::read_to_string(root.join("B.md")).unwrap(), "# B\n");
}

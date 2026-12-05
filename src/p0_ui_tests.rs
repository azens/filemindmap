//! Directory switches exercise the actual App UI and real file/session storage.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Rect, vec2};
use egui_kittest::{
    Harness,
    kittest::{By, Queryable},
};
use tempfile::TempDir;

use crate::{
    App,
    editor::DocumentKind,
    notes::Notes,
    session::{SessionState, SessionStore},
    workspace::Workspace,
};

const ORIGINAL: &str = "# Original project document\n";
const DRAFT: &str = "# Unsaved original-project draft 中文\n";
const SIBLING: &str = "Sibling tab stays available\n";
const ORIGINAL_NOTE: &str = "Original project note\n";
const DESTINATION: &str = "Destination file must stay untouched\n";

fn launch(directory: &Path) -> Harness<'static, App> {
    let fallback = directory.join("other-project");
    let session_file = directory.join("session.json");
    let notes_file = directory.join("notes.json");
    let mut harness = Harness::builder()
        .with_size(vec2(1400.0, 880.0))
        .with_context_setup(crate::fonts::install)
        .build_eframe(move |cc| {
            let mut app = App::with_session(
                None,
                fallback,
                SessionStore::new(session_file),
                &cc.egui_ctx,
            );
            app.notes = Notes::from_file(notes_file);
            app
        });
    harness.run();
    harness
}

fn fixture() -> (TempDir, Harness<'static, App>) {
    fixture_with_destination_note(None)
}

fn fixture_with_destination_note(
    destination_note: Option<&str>,
) -> (TempDir, Harness<'static, App>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("original-project");
    let destination = directory.path().join("other-project");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let file = root.join("alpha.md");
    std::fs::write(&file, ORIGINAL).unwrap();
    std::fs::write(root.join("sibling.txt"), SIBLING).unwrap();
    std::fs::write(destination.join("alpha.md"), DESTINATION).unwrap();
    let mut notes = Notes::from_file(directory.path().join("notes.json"));
    notes.set(&file, ORIGINAL_NOTE.to_owned()).unwrap();

    // Seed the supported on-disk session seam, not a second application model.
    let mut workspace = Workspace::default();
    if let Some(note) = destination_note {
        notes
            .set(&destination.join("alpha.md"), note.to_owned())
            .unwrap();
    }
    workspace.open(file.clone(), DocumentKind::File);
    workspace.open(root.join("sibling.txt"), DocumentKind::File);
    workspace.open(file.clone(), DocumentKind::Note);
    workspace.open(file, DocumentKind::File);
    SessionStore::new(directory.path().join("session.json"))
        .save(&SessionState {
            root,
            ui_scale: 1.0,
            preferences: crate::settings::Preferences {
                watch_on: false,
                ..Default::default()
            },
            workspace: workspace.snapshot(),
        })
        .unwrap();
    let harness = launch(directory.path());
    (directory, harness)
}

fn replace(harness: &mut Harness<'_, App>, old: &str, new: &str) {
    harness
        .query(By::new().label("文档内容").value(old))
        .expect("the document to edit")
        .click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(new.to_owned()));
    harness.run();
    assert!(crate::navigation_ui_tests::has_document(harness, new));
}

fn enter_directory(harness: &mut Harness<'_, App>, directory: &Path) {
    harness.get_by_label("打开").click();
    harness.run();
    harness.get_by_label("文件夹路径").click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(directory.to_str().unwrap().to_owned()));
    harness.key_press(Key::Enter);
    harness.run();
}

fn painted(harness: &Harness<'_, App>, text: &str) -> bool {
    harness.output().shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(label)
            if label.galley.text() == text
            && shape.clip_rect.expand(1.0).contains_rect(label.visual_bounding_rect()))
    })
}

fn persisted_root(directory: &Path) -> PathBuf {
    SessionStore::new(directory.join("session.json"))
        .load()
        .unwrap()
        .expect("the application session remains readable")
        .root
}

#[test]
fn missing_directory_keeps_the_current_project_and_its_unsaved_document() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    let root = directory.path().join("original-project");
    let missing = directory.path().join("missing-project");
    replace(&mut harness, ORIGINAL, DRAFT);

    enter_directory(&mut harness, &missing);
    assert!(
        harness.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(label)
                if label.galley.text().contains(missing.to_str().unwrap())
                && label.galley.text() != missing.to_str().unwrap())
        }),
        "an invalid destination must show a diagnostic, not just the entered path"
    );
    crate::workspace_ui_tests::capture(&mut harness, "p0-missing-directory");
    harness.get_by_label("取消打开").click();
    harness.run();

    assert!(painted(&harness, "original-project"));
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    harness.get_by_label("sibling.txt").click();
    harness.run();
    assert!(crate::navigation_ui_tests::has_document(&harness, SIBLING));
    harness.get_by_label("alpha.md").click();
    harness.run();
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    assert_eq!(persisted_root(directory.path()), root);
    assert_eq!(
        std::fs::read_to_string(root.join("alpha.md")).unwrap(),
        ORIGINAL
    );
    assert!(
        !missing.exists(),
        "a failed switch must not create its destination"
    );
}

fn save_document(harness: &mut Harness<'_, App>, content: &str) {
    harness
        .query(By::new().label("文档内容").value(content))
        .expect("the document to save")
        .click();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
}

fn assert_tabs(harness: &Harness<'_, App>, expected: &[(&str, Rect)]) {
    for &(label, before) in expected {
        let after = harness.get_by_label(label).rect();
        assert!(
            (before.min - after.min).length() < 2.0
                && (before.size() - after.size()).length() < 2.0,
            "{label} must retain its docked position and size: {before:?} -> {after:?}"
        );
    }
}

fn wait_for_checkpoint(harness: &mut Harness<'_, App>, directory: &Path, root: &Path) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while persisted_root(directory) != root {
        assert!(
            Instant::now() < deadline,
            "the switched project must checkpoint"
        );
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn directory_switch_keeps_dirty_file_note_tabs_split_and_undo_then_restores_saved_layout() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    let root = directory.path().join("original-project");
    let destination = directory.path().join("other-project");
    let file = root.join("alpha.md");
    let notes_file = directory.path().join("notes.json");
    const NOTE_DRAFT: &str = "Unsaved note remains associated with the original file 中文\n";

    let alpha = harness.get_by_label("alpha.md").rect();
    crate::workspace_ui_tests::drag(
        &mut harness,
        "sibling.txt",
        alpha.left_center() + vec2(2.0, 0.0),
    );
    assert!(
        harness.get_by_label("sibling.txt").rect().left()
            < harness.get_by_label("alpha.md").rect().left()
    );
    harness.get_by_label("alpha.md").click();
    harness.run();
    replace(&mut harness, ORIGINAL, DRAFT);
    harness.get_by_label("备注 · alpha.md").click();
    harness.run();
    let map_tab_bottom = harness.get_by_label("思维导图").rect().bottom();
    let map_clip = harness
        .output()
        .shapes
        .iter()
        .find_map(|shape| {
            matches!(&shape.shape, egui::Shape::Text(label)
                if label.galley.text() == "original-project"
                && label.visual_bounding_rect().top() >= map_tab_bottom)
            .then_some(shape.clip_rect)
        })
        .expect("the real map's rendered content clip");
    crate::workspace_ui_tests::drag(
        &mut harness,
        "备注 · alpha.md",
        egui::pos2(map_clip.center().x, map_clip.bottom() - 12.0),
    );
    harness.get_by_label("alpha.md").click();
    harness.run();
    assert!(
        harness.get_by_label("备注 · alpha.md").rect().top()
            > harness.get_by_label("思维导图").rect().bottom() + 20.0
    );
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    assert!(crate::navigation_ui_tests::has_document(
        &harness,
        ORIGINAL_NOTE
    ));

    // Prevent the real note debounce from turning this into an already-saved-note
    // test on slower hosts. Retrying after restoring permissions uses the UI too.
    let permissions = std::fs::metadata(&notes_file).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&notes_file, readonly).unwrap();
    replace(&mut harness, ORIGINAL_NOTE, NOTE_DRAFT);
    assert_eq!(
        Notes::from_file(notes_file.clone()).get(&file),
        Some(ORIGINAL_NOTE)
    );
    let labels = [
        "思维导图",
        "预览",
        "sibling.txt",
        "alpha.md",
        "备注 · alpha.md",
    ];
    let tabs = labels.map(|label| (label, harness.get_by_label(label).rect()));

    enter_directory(&mut harness, &destination);
    assert!(harness.query_by_label("文件夹路径").is_none());
    assert!(painted(&harness, "other-project"));
    assert_tabs(&harness, &tabs);
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    assert!(crate::navigation_ui_tests::has_document(
        &harness, NOTE_DRAFT
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), ORIGINAL);
    assert_eq!(
        Notes::from_file(notes_file.clone()).get(&file),
        Some(ORIGINAL_NOTE)
    );
    crate::workspace_ui_tests::capture(&mut harness, "p0-switched-dirty-split");

    for (draft, original) in [(DRAFT, ORIGINAL), (NOTE_DRAFT, ORIGINAL_NOTE)] {
        harness
            .query(By::new().label("文档内容").value(draft))
            .expect("the document whose undo history is retained")
            .click();
        harness.run();
        harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        harness.run();
        assert!(crate::navigation_ui_tests::has_document(&harness, original));
        harness.key_press_modifiers(
            Modifiers {
                shift: true,
                ..Modifiers::COMMAND
            },
            Key::Z,
        );
        harness.run();
        assert!(crate::navigation_ui_tests::has_document(&harness, draft));
    }

    save_document(&mut harness, DRAFT);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), DRAFT);
    assert_eq!(
        std::fs::read_to_string(destination.join("alpha.md")).unwrap(),
        DESTINATION
    );
    std::fs::set_permissions(&notes_file, permissions).unwrap();
    save_document(&mut harness, NOTE_DRAFT);
    let notes = Notes::from_file(notes_file);
    assert_eq!(notes.get(&file), Some(NOTE_DRAFT));
    assert_eq!(notes.get(&destination.join("alpha.md")), None);
    wait_for_checkpoint(&mut harness, directory.path(), &destination);
    let tabs = labels.map(|label| (label, harness.get_by_label(label).rect()));
    drop(harness);

    let mut restored = launch(directory.path());
    assert!(painted(&restored, "other-project"));
    assert_tabs(&restored, &tabs);
    assert!(crate::navigation_ui_tests::has_document(&restored, DRAFT));
    assert!(crate::navigation_ui_tests::has_document(
        &restored, NOTE_DRAFT
    ));
    restored.get_by_label("sibling.txt").click();
    restored.run();
    assert!(crate::navigation_ui_tests::has_document(&restored, SIBLING));
    restored.get_by_label("alpha.md").click();
    restored.run();
    assert!(crate::navigation_ui_tests::has_document(&restored, DRAFT));
    crate::workspace_ui_tests::capture(&mut restored, "p0-restored-switched-split");
}

#[test]
fn switching_away_from_deleted_project_keeps_the_draft_and_never_saves_into_the_new_root() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    let root = directory.path().join("original-project");
    let destination = directory.path().join("other-project");
    replace(&mut harness, ORIGINAL, DRAFT);
    std::fs::remove_dir_all(&root).unwrap();

    enter_directory(&mut harness, &destination);
    assert!(painted(&harness, "other-project"));
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    save_document(&mut harness, DRAFT);
    assert!(harness.query_all_by_label_contains("失败").next().is_some());
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    assert!(
        !root.exists(),
        "saving must not silently recreate a deleted project"
    );
    assert_eq!(
        std::fs::read_to_string(destination.join("alpha.md")).unwrap(),
        DESTINATION
    );
    crate::workspace_ui_tests::capture(&mut harness, "p0-deleted-original-save-error");

    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("alpha.md"), ORIGINAL).unwrap();
    save_document(&mut harness, DRAFT);
    assert_eq!(
        std::fs::read_to_string(root.join("alpha.md")).unwrap(),
        DRAFT
    );
    assert_eq!(
        std::fs::read_to_string(destination.join("alpha.md")).unwrap(),
        DESTINATION
    );
}

fn fill_association(harness: &mut Harness<'_, App>, original: &Path, destination: &Path) {
    crate::workbench_ui_tests::more_action(harness, "重新关联文件…");
    for (label, path) in [("关联原路径", original), ("关联目标路径", destination)] {
        harness.get_by_label(label).click();
        harness.run();
        harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        harness.event(egui::Event::Text(path.to_str().unwrap().to_owned()));
        harness.run();
    }
}

#[test]
fn manual_reassociation_after_real_rename_retains_dirty_text_and_saves_the_new_path() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    let root = directory.path().join("original-project");
    let original = root.join("alpha.md");
    let renamed = root.join("renamed.md");
    replace(&mut harness, ORIGINAL, DRAFT);
    std::fs::rename(&original, &renamed).unwrap();

    fill_association(&mut harness, &original, &renamed);
    harness.get_by_label("确认重新关联").click();
    harness.run();
    assert!(harness.query_by_label("关联原路径").is_none());
    harness.get_by_label("renamed.md");
    harness.get_by_label("备注 · renamed.md");
    assert!(harness.query_by_label("alpha.md").is_none());
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    assert_eq!(std::fs::read_to_string(&renamed).unwrap(), ORIGINAL);
    let notes = Notes::from_file(directory.path().join("notes.json"));
    assert_eq!(notes.get(&original), None);
    assert_eq!(notes.get(&renamed), Some(ORIGINAL_NOTE));

    // No refocusing: successful confirmation must return Cmd+S to the draft.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert_eq!(std::fs::read_to_string(&renamed).unwrap(), DRAFT);
    assert!(!original.exists());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("other-project/alpha.md")).unwrap(),
        DESTINATION
    );
    crate::workspace_ui_tests::capture(&mut harness, "p0-manual-reassociated-draft");
}

#[test]
fn manual_reassociation_note_conflict_preserves_both_notes_files_and_the_original_buffer() {
    let _guard = crate::ui_test_support::rendering_guard();
    const DESTINATION_NOTE: &str = "Destination already owns this note 中文\n";
    let (directory, mut harness) = fixture_with_destination_note(Some(DESTINATION_NOTE));
    let original = directory.path().join("original-project").join("alpha.md");
    let destination = directory.path().join("other-project").join("alpha.md");
    replace(&mut harness, ORIGINAL, DRAFT);
    let moved = original.with_file_name("moved.md");
    std::fs::rename(&original, &moved).unwrap();

    fill_association(&mut harness, &original, &destination);
    harness.get_by_label("确认重新关联").click();
    harness.run();
    harness.get_by_label("关联原路径");
    assert!(
        harness
            .query_all_by_label_contains("目标已有备注")
            .next()
            .is_some()
    );
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read_to_string(&destination).unwrap(), DESTINATION);
    let notes = Notes::from_file(directory.path().join("notes.json"));
    assert_eq!(notes.get(&original), Some(ORIGINAL_NOTE));
    assert_eq!(notes.get(&destination), Some(DESTINATION_NOTE));
    crate::workspace_ui_tests::capture(&mut harness, "p0-manual-association-conflict");

    harness.get_by_label("关闭关联").click();
    harness.run();
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    harness.run();
    assert!(harness.query_all_by_label_contains("失败").next().is_some());
    assert!(crate::navigation_ui_tests::has_document(&harness, DRAFT));
    assert!(!original.exists());
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read_to_string(&destination).unwrap(), DESTINATION);
}

#[test]
fn closing_or_escaping_manual_association_returns_the_save_shortcut_to_the_original_document() {
    let _guard = crate::ui_test_support::rendering_guard();
    let (directory, mut harness) = fixture();
    let original = directory.path().join("original-project").join("alpha.md");
    let destination = directory.path().join("other-project").join("alpha.md");
    let mut previous = ORIGINAL;
    for (escape, draft) in [
        (false, DRAFT),
        (true, "# A second draft survives Escape from association\n"),
    ] {
        replace(&mut harness, previous, draft);
        fill_association(&mut harness, &original, &destination);
        if escape {
            harness.key_press(Key::Escape);
        } else {
            harness.get_by_label("关闭关联").click();
        }
        harness.run();
        assert!(harness.query_by_label("关联原路径").is_none());
        assert!(harness.query_by_label("保存并关闭").is_none());
        assert!(crate::navigation_ui_tests::has_document(&harness, draft));
        assert_eq!(std::fs::read_to_string(&original).unwrap(), previous);
        harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
        harness.run();
        assert_eq!(std::fs::read_to_string(&original).unwrap(), draft);
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), DESTINATION);
        previous = draft;
    }
    let notes = Notes::from_file(directory.path().join("notes.json"));
    assert_eq!(notes.get(&original), Some(ORIGINAL_NOTE));
    assert_eq!(notes.get(&destination), None);
}

#[test]
fn root_reassociation_rejects_a_file_before_persisting_then_accepts_the_moved_directory() {
    let _guard = crate::ui_test_support::rendering_guard();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("original-project");
    let moved = directory.path().join("moved-project");
    let file = directory.path().join("unrelated.txt");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(&file, "unrelated bytes").unwrap();
    let store = directory.path().join("notes.json");
    Notes::from_file(store.clone())
        .set(&root, "project root note".into())
        .unwrap();
    let before = std::fs::read(&store).unwrap();
    let mut workspace = Workspace::default();
    workspace.open(root.clone(), DocumentKind::Note);
    SessionStore::new(directory.path().join("session.json"))
        .save(&SessionState {
            root: root.clone(),
            ui_scale: 1.0,
            preferences: crate::settings::Preferences {
                watch_on: false,
                ..Default::default()
            },
            workspace: workspace.snapshot(),
        })
        .unwrap();
    let mut harness = launch(directory.path());
    std::fs::rename(&root, &moved).unwrap();
    fill_association(&mut harness, &root, &file);
    harness.get_by_label("确认重新关联").click();
    harness.run();
    assert!(harness.query_by_label("关联原路径").is_some());
    assert_eq!(std::fs::read(&store).unwrap(), before);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "unrelated bytes");
    harness.get_by_label("关联目标路径").click();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(egui::Event::Text(moved.display().to_string()));
    harness.get_by_label("确认重新关联").click();
    harness.run();
    assert!(harness.query_by_label("关联原路径").is_none());
    let restored = Notes::from_file(store);
    assert_eq!(restored.get(&root), None);
    assert_eq!(restored.get(&moved), Some("project root note"));
    harness.get_by_label("打开").click();
    harness.run();
    assert_eq!(
        harness.get_by_label("文件夹路径").value().as_deref(),
        moved.to_str()
    );
}

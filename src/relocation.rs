//! Reassociate reading-layer data after an evidenced move; never move filesystem entries.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::editor::{DocumentKind, Editors};
use crate::notes::Notes;
use crate::workspace::Workspace;

/// Validate every destination and collision before persisting notes. Only after persistence
/// succeeds are live buffers and panes rebased, without replacing either identity or state.
pub fn reassociate(
    old: &Path,
    new: &Path,
    notes: &mut Notes,
    editors: &mut Editors,
    workspace: &mut Workspace,
) -> io::Result<()> {
    validate_paths(old, new)?;
    if !has_association(old, notes, editors, workspace) {
        return Ok(());
    }
    for path in notes.paths() {
        if let Some(destination) = rebased_path(path, old, new) {
            association_metadata(&destination)?;
            validate_destination_collision(
                &destination,
                old,
                editors.paths().chain(workspace.paths()),
            )?;
        }
    }
    validate_documents(old, new, notes, || editors.paths().chain(workspace.paths()))?;
    notes.rebase(old, new)?;
    editors.rebase_paths(old, new);
    workspace.rebase_paths(old, new);
    Ok(())
}

pub fn has_association(
    old: &Path,
    notes: &Notes,
    editors: &Editors,
    workspace: &Workspace,
) -> bool {
    notes.paths().any(|path| path.starts_with(old))
        || editors
            .paths()
            .chain(workspace.paths())
            .any(|(path, _)| path.starts_with(old))
}

fn validate_paths(old: &Path, new: &Path) -> io::Result<()> {
    for path in [old, new] {
        if !path.is_absolute() || path.to_str().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "请输入有效的完整路径",
            ));
        }
    }
    if old == new || old.starts_with(new) || new.starts_with(old) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "原路径与目标路径不能相同或相互包含",
        ));
    }
    association_metadata(new)?;
    match std::fs::symlink_metadata(old) {
        Ok(source)
            if (source.is_file() || source.is_dir())
                && std::fs::canonicalize(old)? == std::fs::canonicalize(new)? => {}
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "原路径仍存在；未重新关联，避免误关联到其他文件",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

fn association_metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || path.components().collect::<PathBuf>().as_os_str() != path.as_os_str()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "目标及其子路径必须规范，不能包含 .、.. 或多余分隔符",
        ));
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "目标必须是现有的普通文件或目录，不能是符号链接：{}",
                path.display()
            ),
        ));
    }
    Ok(metadata)
}

fn validate_documents<'a, I: Iterator<Item = (&'a Path, DocumentKind)>>(
    old: &Path,
    new: &Path,
    notes: &Notes,
    documents: impl Fn() -> I,
) -> io::Result<()> {
    for (source, kind) in documents() {
        let Some(destination) = rebased_path(source, old, new) else {
            continue;
        };
        let metadata = association_metadata(&destination)?;
        if kind == DocumentKind::File && !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("文件编辑器的目标不是普通文件：{}", destination.display()),
            ));
        }
        validate_destination_collision(&destination, old, documents())?;
        notes.validate_destination(&destination, old)?;
    }
    Ok(())
}

fn validate_destination_collision<'a>(
    destination: &Path,
    old: &Path,
    documents: impl Iterator<Item = (&'a Path, DocumentKind)>,
) -> io::Result<()> {
    let canonical_destination = std::fs::canonicalize(destination)?;
    for (other, _) in documents {
        if other.starts_with(old) {
            continue;
        }
        if other == destination
            || std::fs::canonicalize(other).is_ok_and(|path| path == canonical_destination)
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "目标已在编辑器中打开；未合并或覆盖任何内容：{}",
                    other.display()
                ),
            ));
        }
    }
    Ok(())
}

pub(crate) fn rebased_path(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let suffix = path.strip_prefix(old).ok()?;
    let mut destination: PathBuf = new.components().collect();
    let mut needs_separator = destination.file_name().is_some();
    for component in suffix.components() {
        if matches!(component, Component::CurDir) {
            continue;
        }
        // PathBuf::push would collapse ParentDir on Windows verbatim paths before validation.
        let raw = destination.as_mut_os_string();
        if needs_separator {
            raw.push(std::path::MAIN_SEPARATOR_STR);
        }
        raw.push(component.as_os_str());
        needs_separator = true;
    }
    Some(destination)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Key, Modifiers, vec2};
    use egui_kittest::{Harness, kittest::Queryable};

    fn launch(root: &Path, file: &Path, store: &Path) -> Harness<'static, crate::App> {
        let root = root.to_owned();
        let file = file.to_owned();
        let store = store.to_owned();
        let mut harness = Harness::builder()
            .with_size(vec2(1400.0, 880.0))
            .with_context_setup(crate::fonts::install)
            .build_eframe(move |_| {
                let mut app = crate::App::new(root);
                app.selected = Some(file.clone());
                app.pending_file = Some(file);
                app.notes = Notes::from_file(store);
                app.watch_on = false;
                app.watcher = None;
                app
            });
        harness.run();
        harness
    }

    fn replace(harness: &mut Harness<'_, crate::App>, label: &str, text: &str) {
        harness.get_by_label(label).click();
        harness.run();
        harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        harness.event(egui::Event::Text(text.to_owned()));
        harness.run();
    }

    fn assert_content(harness: &Harness<'_, crate::App>, expected: &str) {
        assert_eq!(
            harness.get_by_label("文档内容").value().as_deref(),
            Some(expected)
        );
    }

    fn manual_reassociate(harness: &mut Harness<'_, crate::App>, old: &Path, new: &Path) {
        harness.get_by_label("更多").click();
        harness.run();
        harness.get_by_label("重新关联文件…").click();
        harness.run();
        replace(harness, "关联原路径", old.to_str().unwrap());
        replace(harness, "关联目标路径", new.to_str().unwrap());
        harness.get_by_label("确认重新关联").click();
        harness.run();
    }

    #[test]
    fn directory_reassociation_retains_dirty_file_note_layout_and_file_undo() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(&old).unwrap();
        let file = old.join("child.md");
        std::fs::write(&file, "original file\n").unwrap();
        let store = directory.path().join("notes.json");
        Notes::from_file(store.clone())
            .set(&file, "saved note".into())
            .unwrap();
        let mut harness = launch(&root, &file, &store);
        replace(&mut harness, "文档内容", "dirty file 中文\n");
        let map = harness.get_by_label("思维导图").rect();
        crate::workspace_ui_tests::drag(
            &mut harness,
            "child.md",
            map.right_center() + vec2(8.0, 0.0),
        );
        harness.get_by_label("更多").click();
        harness.run();
        harness.get_by_label("备注").click();
        harness.run();
        replace(&mut harness, "文档内容", "dirty note 🦀");
        harness.get_by_label("child.md").click();
        harness.run();
        let document_rect = harness.get_by_label("文档内容").rect();
        std::fs::rename(&old, &new).unwrap();

        manual_reassociate(&mut harness, &old, &new);

        assert!(harness.query_by_label("确认重新关联").is_none());
        assert_content(&harness, "dirty file 中文\n");
        assert_eq!(harness.get_by_label("文档内容").rect(), document_rect);
        assert_eq!(
            std::fs::read_to_string(new.join("child.md")).unwrap(),
            "original file\n"
        );
        assert!(!old.exists());
        harness.get_by_label("文档内容").click();
        harness.run();
        harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        harness.run();
        assert_content(&harness, "original file\n");
        harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
        harness.run();
        assert_content(&harness, "dirty file 中文\n");
        harness.get_by_label("保存").click();
        harness.run();
        assert_eq!(
            std::fs::read_to_string(new.join("child.md")).unwrap(),
            "dirty file 中文\n"
        );
        harness.get_by_label("备注 · child.md").click();
        harness.run();
        assert_content(&harness, "dirty note 🦀");
        harness.get_by_label("文档内容").click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        let saved = Notes::from_file(store);
        assert_eq!(saved.get(&new.join("child.md")), Some("dirty note 🦀"));
        assert_eq!(saved.get(&file), None);
        assert!(!file.exists());
    }

    #[test]
    fn unsaved_note_cannot_overwrite_a_closed_saved_destination_note() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let old = root.join("old.md");
        let new = root.join("new.md");
        std::fs::write(&old, "file bytes").unwrap();
        let store = directory.path().join("notes.json");
        Notes::from_file(store.clone())
            .set(&new, "closed destination note".into())
            .unwrap();
        let mut harness = launch(&root, &old, &store);
        harness.get_by_label("更多").click();
        harness.run();
        harness.get_by_label("备注").click();
        harness.run();
        replace(&mut harness, "文档内容", "brand new source draft");
        assert_eq!(Notes::from_file(store.clone()).get(&old), None);
        std::fs::rename(&old, &new).unwrap();

        manual_reassociate(&mut harness, &old, &new);

        if let Some(close) = harness.query_by_label("关闭关联") {
            close.click();
            harness.run();
        }
        assert_content(&harness, "brand new source draft");
        harness.get_by_label("文档内容").click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        let saved = Notes::from_file(store);
        assert_eq!(saved.get(&new), Some("closed destination note"));
        assert_eq!(saved.get(&old), Some("brand new source draft"));
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "file bytes");
        assert!(!old.exists());
    }

    #[cfg(unix)]
    #[test]
    fn unsaved_descendant_note_cannot_reassociate_into_a_closed_note_parent_alias() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        let old = root.join("old");
        let new = root.join("new");
        let alias = directory.path().join("alias");
        std::fs::create_dir_all(&old).unwrap();
        let file = old.join("child.md");
        std::fs::write(&file, "child bytes").unwrap();
        std::os::unix::fs::symlink(&new, &alias).unwrap();
        let closed_note = alias.join("child.md");
        let store = directory.path().join("notes.json");
        Notes::from_file(store.clone())
            .set(&closed_note, "closed alias note".into())
            .unwrap();
        let mut harness = launch(&root, &file, &store);
        harness.get_by_label("更多").click();
        harness.run();
        harness.get_by_label("备注").click();
        harness.run();
        replace(&mut harness, "文档内容", "new descendant draft");
        assert_eq!(Notes::from_file(store.clone()).get(&file), None);
        std::fs::rename(&old, &new).unwrap();

        manual_reassociate(&mut harness, &old, &new);

        assert!(
            harness
                .query_all_by_label_contains("目标已有备注")
                .next()
                .is_some()
        );
        harness.get_by_label("关闭关联").click();
        harness.run();
        assert_content(&harness, "new descendant draft");
        harness.get_by_label("文档内容").click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        let saved = Notes::from_file(store);
        assert_eq!(saved.get(&closed_note), Some("closed alias note"));
        assert_eq!(saved.get(&file), Some("new descendant draft"));
        assert_eq!(saved.get(&new.join("child.md")), None);
        assert_eq!(
            std::fs::read_to_string(new.join("child.md")).unwrap(),
            "child bytes"
        );
        assert!(!old.exists());
    }

    #[test]
    fn unsaved_note_reassociation_preserves_paths_and_draft_when_store_baseline_changed() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let old = root.join("old.md");
        let new = root.join("new.md");
        std::fs::write(&old, "file bytes").unwrap();
        let store = directory.path().join("notes.json");
        let mut harness = launch(&root, &old, &store);
        harness.get_by_label("更多").click();
        harness.run();
        harness.get_by_label("备注").click();
        harness.run();
        replace(&mut harness, "文档内容", "new source draft");
        assert_eq!(Notes::from_file(store.clone()).get(&old), None);
        std::fs::rename(&old, &new).unwrap();
        let external = b"{\"external.md\":\"externally saved note\"}";
        std::fs::write(&store, external).unwrap();

        manual_reassociate(&mut harness, &old, &new);

        assert!(
            harness
                .query_all_by_label_contains("重新关联失败")
                .next()
                .is_some()
        );
        assert_eq!(std::fs::read(&store).unwrap(), external);
        harness.get_by_label("关闭关联").click();
        harness.run();
        harness.get_by_label("备注 · old.md");
        assert_content(&harness, "new source draft");
        harness.get_by_label("文档内容").click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(std::fs::read(&store).unwrap(), external);
        assert_content(&harness, "new source draft");
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "file bytes");
        assert!(!old.exists());
    }

    #[test]
    fn unrelated_reassociation_does_not_require_writing_or_repairing_invalid_notes() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        std::fs::write(&new, "file bytes").unwrap();
        let store = directory.path().join("notes.json");
        let invalid = b"{invalid notes";
        std::fs::write(&store, invalid).unwrap();
        let mut notes = Notes::from_file(store.clone());
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();

        reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).unwrap();

        assert_eq!(std::fs::read(&store).unwrap(), invalid);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "file bytes");
        assert!(!old.exists());
    }

    #[test]
    fn destination_editor_collision_preserves_both_dirty_buffers_and_note_store() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let old = root.join("old.md");
        let new = root.join("new.md");
        std::fs::write(&old, "source file\n").unwrap();
        let store = directory.path().join("notes.json");
        Notes::from_file(store.clone())
            .set(&old, "source note".into())
            .unwrap();
        let original_store = std::fs::read(&store).unwrap();
        let mut harness = launch(&root, &old, &store);
        replace(&mut harness, "文档内容", "source draft");
        std::fs::rename(&old, &new).unwrap();
        harness.state_mut().pending_file = Some(new.clone());
        harness.run();
        replace(&mut harness, "文档内容", "destination draft");

        manual_reassociate(&mut harness, &old, &new);

        assert!(
            harness
                .query_all_by_label_contains("目标已在编辑器中打开")
                .next()
                .is_some()
        );
        assert_eq!(std::fs::read(&store).unwrap(), original_store);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "source file\n");
        harness.get_by_label("关闭关联").click();
        harness.run();
        harness.get_by_label("old.md").click();
        harness.run();
        assert_content(&harness, "source draft");
        harness.get_by_label("保存").click();
        harness.run();
        assert!(
            !old.exists(),
            "failed reassociation must not redirect or recreate the old file"
        );
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "source file\n");
        harness.get_by_label("new.md").click();
        harness.run();
        assert_content(&harness, "destination draft");
        harness.get_by_label("保存").click();
        harness.run();
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "destination draft");
    }

    #[test]
    fn failed_note_persistence_keeps_original_editor_association_until_explicit_retry() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let old = root.join("old.md");
        let new = root.join("new.md");
        std::fs::write(&old, "file bytes").unwrap();
        let store = directory.path().join("notes.json");
        Notes::from_file(store.clone())
            .set(&old, "saved note".into())
            .unwrap();
        let original_store = std::fs::read(&store).unwrap();
        let mut harness = launch(&root, &old, &store);
        replace(&mut harness, "文档内容", "draft survives");
        std::fs::rename(&old, &new).unwrap();
        let permissions = std::fs::metadata(&store).unwrap().permissions();
        let mut readonly = permissions.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&store, readonly).unwrap();

        manual_reassociate(&mut harness, &old, &new);

        assert!(
            harness
                .query_all_by_label_contains("重新关联失败")
                .next()
                .is_some()
        );
        assert_eq!(std::fs::read(&store).unwrap(), original_store);
        harness.get_by_label("关闭关联").click();
        harness.run();
        assert_content(&harness, "draft survives");
        harness.get_by_label("old.md");
        harness.get_by_label("保存").click();
        harness.run();
        assert!(!old.exists());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "file bytes");
        std::fs::set_permissions(&store, permissions).unwrap();
        manual_reassociate(&mut harness, &old, &new);
        harness.get_by_label("new.md");
        assert_content(&harness, "draft survives");
        harness.get_by_label("保存").click();
        harness.run();
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "draft survives");
        assert_eq!(Notes::from_file(store).get(&new), Some("saved note"));
    }

    #[test]
    fn invalid_destination_type_missing_target_and_reused_source_never_change_associations() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "preserve note".into()).unwrap();
        let original = std::fs::read(&store).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(old.clone(), DocumentKind::File);
        assert!(reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).is_err());
        std::fs::create_dir(&new).unwrap();
        assert!(reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).is_err());
        std::fs::remove_dir(&new).unwrap();
        std::fs::write(&new, "destination bytes").unwrap();
        std::fs::write(&old, "reused original bytes").unwrap();
        assert!(reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).is_err());
        assert_eq!(notes.get(&old), Some("preserve note"));
        assert_eq!(notes.get(&new), None);
        assert_eq!(std::fs::read(&store).unwrap(), original);
        assert_eq!(
            std::fs::read_to_string(&old).unwrap(),
            "reused original bytes"
        );
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "destination bytes");
    }

    #[test]
    fn unopened_workspace_destination_collision_is_rejected_before_notes_are_persisted() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        std::fs::write(&new, "destination bytes").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "preserve note".into()).unwrap();
        let original = std::fs::read(&store).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(old.clone(), DocumentKind::File);
        workspace.open(new.clone(), DocumentKind::Note);

        assert_eq!(
            reassociate(&old, &new, &mut notes, &mut editors, &mut workspace)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );

        assert_eq!(notes.get(&old), Some("preserve note"));
        assert_eq!(notes.get(&new), None);
        assert_eq!(std::fs::read(&store).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "destination bytes");
    }

    #[test]
    fn unrelated_prefix_sibling_is_a_noop_and_directory_targets_require_all_noted_children() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        std::fs::create_dir(&new).unwrap();
        let neighbor = directory.path().join("old-neighbor.md");
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&neighbor, "unrelated note".into()).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(neighbor.clone(), DocumentKind::Note);
        let original = std::fs::read(&store).unwrap();
        assert!(!has_association(&old, &notes, &editors, &workspace));
        reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).unwrap();
        assert_eq!(std::fs::read(&store).unwrap(), original);
        assert_eq!(notes.get(&neighbor), Some("unrelated note"));
        notes
            .set(&old.join("missing.md"), "orphaned child note".into())
            .unwrap();
        let original = std::fs::read(&store).unwrap();

        assert!(reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).is_err());

        assert_eq!(
            notes.get(&old.join("missing.md")),
            Some("orphaned child note")
        );
        assert_eq!(std::fs::read(&store).unwrap(), original);
        assert!(!old.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_destinations_and_live_editor_alias_collisions_preserve_original_notes() {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let real = directory.path().join("real");
        let alias = directory.path().join("alias");
        std::fs::create_dir(&real).unwrap();
        let new = real.join("new.md");
        std::fs::write(&new, "destination bytes").unwrap();
        symlink(&real, &alias).unwrap();
        let link = directory.path().join("link.md");
        symlink(&new, &link).unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "preserve note".into()).unwrap();
        let original = std::fs::read(&store).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(old.clone(), DocumentKind::File);
        assert!(reassociate(&old, &link, &mut notes, &mut editors, &mut workspace).is_err());
        workspace.open(alias.join("new.md"), DocumentKind::Note);
        assert_eq!(
            reassociate(&old, &new, &mut notes, &mut editors, &mut workspace)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(notes.get(&old), Some("preserve note"));
        assert_eq!(std::fs::read(&store).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "destination bytes");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn stored_source_note_cannot_reassociate_into_an_open_destination_note() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        std::fs::write(&new, "file bytes").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes
            .set(&old, "source note recovered after restart".into())
            .unwrap();
        let original = std::fs::read(&store).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(new.clone(), DocumentKind::Note);

        assert_eq!(
            reassociate(&old, &new, &mut notes, &mut editors, &mut workspace)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );

        assert_eq!(notes.get(&old), Some("source note recovered after restart"));
        assert_eq!(notes.get(&new), None);
        assert_eq!(std::fs::read(&store).unwrap(), original);
    }

    #[test]
    fn saved_note_can_be_manually_reassociated_after_restart_without_a_watcher() {
        let _guard = crate::ui_test_support::rendering_guard();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let old = root.join("old.md");
        let new = root.join("new.md");
        std::fs::write(&old, "file stays untouched").unwrap();
        let store = directory.path().join("notes.json");
        Notes::from_file(store.clone())
            .set(&old, "recover saved note 中文".into())
            .unwrap();
        std::fs::rename(&old, &new).unwrap();
        let reopened_store = store.clone();
        let mut harness = Harness::builder()
            .with_size(vec2(1400.0, 880.0))
            .with_context_setup(crate::fonts::install)
            .build_eframe(move |_| {
                let mut app = crate::App::new(root);
                app.notes = Notes::from_file(reopened_store);
                app.watch_on = false;
                app.watcher = None;
                app
            });
        harness.run();

        manual_reassociate(&mut harness, &old, &new);

        assert!(harness.query_by_label("确认重新关联").is_none());
        let reopened_notes = Notes::from_file(store);
        assert_eq!(reopened_notes.get(&old), None);
        assert_eq!(reopened_notes.get(&new), Some("recover saved note 中文"));
        harness.state_mut().pending_note = Some(new.clone());
        harness.run();
        assert_content(&harness, "recover saved note 中文");
        assert_eq!(
            std::fs::read_to_string(&new).unwrap(),
            "file stays untouched"
        );
        assert!(!old.exists());
    }

    #[test]
    fn dotted_destination_cannot_create_an_association_the_directory_view_cannot_find() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("./new.md");
        std::fs::write(&new, "destination bytes").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "source note".into()).unwrap();
        let original = std::fs::read(&store).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();

        assert!(reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).is_err());

        assert_eq!(notes.get(&old), Some("source note"));
        assert_eq!(std::fs::read(&store).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn distinct_hardlink_names_cannot_steal_original_notes_despite_identical_file_identity() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        std::fs::write(&old, "same entry bytes").unwrap();
        std::fs::hard_link(&old, &new).unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "same entry note".into()).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(old.clone(), DocumentKind::File);

        assert_eq!(
            reassociate(&old, &new, &mut notes, &mut editors, &mut workspace)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );

        assert_eq!(notes.get(&old), Some("same entry note"));
        assert_eq!(Notes::from_file(store).get(&new), None);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "same entry bytes");
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "same entry bytes");
    }

    #[test]
    fn legacy_source_path_with_parent_components_can_be_recovered_without_changing_file_bytes() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("existing-parent")).unwrap();
        let old = directory.path().join("existing-parent/../old.md");
        let new = directory.path().join("new.md");
        std::fs::write(&old, "real document").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "legacy associated note".into()).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(old.clone(), DocumentKind::File);

        reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).unwrap();

        let restored = Notes::from_file(store);
        assert_eq!(restored.get(&new), Some("legacy associated note"));
        assert_eq!(restored.get(&old), None);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "real document");
        assert!(!old.exists());
    }

    #[test]
    fn legacy_descendant_cannot_escape_the_reassociated_directory() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(directory.path().join("sibling.md"), "sibling bytes").unwrap();
        let alias = old.join("../sibling.md");
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&alias, "sibling note".into()).unwrap();
        let before = std::fs::read(&store).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();

        assert!(reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).is_err());

        assert_eq!(std::fs::read(&store).unwrap(), before);
        assert_eq!(notes.get(&alias), Some("sibling note"));
        assert_eq!(
            std::fs::read_to_string(directory.path().join("sibling.md")).unwrap(),
            "sibling bytes"
        );
    }

    #[test]
    fn legacy_relative_spelling_is_projected_to_a_visible_native_note_path() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        std::fs::create_dir_all(old.join("sub")).unwrap();
        std::fs::write(old.join("sub").join("child.md"), "document bytes").unwrap();
        let legacy = old.join("sub/./child.md");
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&legacy, "legacy note".into()).unwrap();
        std::fs::rename(&old, &new).unwrap();
        #[cfg(windows)]
        let new = std::fs::canonicalize(new).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(legacy.clone(), DocumentKind::Note);

        reassociate(&old, &new, &mut notes, &mut editors, &mut workspace).unwrap();

        let restored = Notes::from_file(store);
        assert_eq!(
            restored.get(&new.join("sub").join("child.md")),
            Some("legacy note")
        );
        assert_eq!(restored.get(&legacy), None);
        assert_eq!(
            std::fs::read_to_string(new.join("sub").join("child.md")).unwrap(),
            "document bytes"
        );
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_destination_cannot_hide_an_escaping_legacy_suffix() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        let sibling = directory.path().join("sibling.md");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(&sibling, "sibling bytes").unwrap();
        let mut alias = old.as_os_str().to_owned();
        alias.push(r"\..\sibling.md");
        let alias = PathBuf::from(alias);
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&alias, "sibling note".into()).unwrap();
        let before = std::fs::read(&store).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let new = std::fs::canonicalize(new).unwrap();
        let mut editors = Editors::new();
        let mut workspace = Workspace::default();
        workspace.open(alias.clone(), DocumentKind::Note);

        assert_eq!(
            reassociate(&old, &new, &mut notes, &mut editors, &mut workspace)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        assert_eq!(std::fs::read(&store).unwrap(), before);
        assert_eq!(Notes::from_file(store).get(&alias), Some("sibling note"));
        assert_eq!(std::fs::read_to_string(sibling).unwrap(), "sibling bytes");
    }
}

//! 节点备注：一份 JSON 存在用户目录，key 是文件的绝对路径。
//!
//! 备注不写进被浏览的目录，避免污染用户文件；只有可靠的重命名事件或
//! 用户显式重新关联时，才事务性地迁移路径（包含目录下的备注）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Notes {
    file: PathBuf,
    map: HashMap<String, String>,
    baseline: Option<Vec<u8>>,
    load_error: Option<String>,
}

impl Notes {
    pub fn load() -> Self {
        Self::from_file(store_dir().join("notes.json"))
    }

    pub fn from_file(file: PathBuf) -> Self {
        let (map, baseline, load_error) = match std::fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(map) => (map, Some(bytes), None),
                Err(error) => (HashMap::new(), Some(bytes), Some(error.to_string())),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (HashMap::new(), None, None)
            }
            Err(error) => (HashMap::new(), None, Some(error.to_string())),
        };
        Self {
            file,
            map,
            baseline,
            load_error,
        }
    }

    pub fn get(&self, p: &Path) -> Option<&str> {
        self.map
            .get(p.to_string_lossy().as_ref())
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
    }

    pub fn has(&self, p: &Path) -> bool {
        self.get(p).is_some()
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.map.keys().map(Path::new)
    }

    pub fn set(&mut self, p: &Path, text: String) -> std::io::Result<()> {
        let key = p.to_string_lossy().into_owned();
        let previous = if text.trim().is_empty() {
            self.map.remove(&key)
        } else {
            self.map.insert(key, text)
        };
        if let Err(error) = self.persist() {
            let key = p.to_string_lossy().into_owned();
            if let Some(previous) = previous {
                self.map.insert(key, previous);
            } else {
                self.map.remove(&key);
            }
            return Err(error);
        }
        Ok(())
    }

    /// Check stored notes even when the migrating document has never been saved.
    pub(crate) fn validate_destination(
        &self,
        destination: &Path,
        old: &Path,
    ) -> std::io::Result<()> {
        let canonical_destination = std::fs::canonicalize(destination).ok();
        for other in self.paths().filter(|path| !path.starts_with(old)) {
            if other == destination
                || canonical_destination.as_ref().is_some_and(|destination| {
                    std::fs::canonicalize(other).is_ok_and(|path| path == *destination)
                })
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("目标已有备注，未覆盖：{}", other.display()),
                ));
            }
        }
        Ok(())
    }

    /// Persist the entire subtree migration before committing its in-memory association.
    /// The caller validates filesystem types and live editor collisions before this call.
    pub fn rebase(&mut self, old: &Path, new: &Path) -> std::io::Result<()> {
        if old == new || old.starts_with(new) || new.starts_with(old) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "原路径与目标路径不能相同或相互包含",
            ));
        }
        if old.to_str().is_none() || new.to_str().is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "备注关联路径必须是有效的 UTF-8",
            ));
        }
        self.verify_baseline()?;
        let mut moves = HashMap::new();
        for key in self.map.keys() {
            if let Ok(suffix) = Path::new(key).strip_prefix(old) {
                let destination = if suffix.as_os_str().is_empty() {
                    new.to_owned()
                } else {
                    new.join(suffix)
                };
                if moves.contains_key(&destination) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        format!(
                            "目标已有备注或多个原备注指向同一目标，未覆盖：{}",
                            destination.display()
                        ),
                    ));
                }
                moves.insert(destination, key.clone());
            }
        }
        if moves.is_empty() {
            return Ok(());
        }
        for destination in moves.keys() {
            self.validate_destination(destination, old)?;
        }
        for (destination, source) in &moves {
            let text = self.map.remove(source).expect("validated source note");
            self.map.insert(
                destination
                    .to_str()
                    .expect("UTF-8 note destination")
                    .to_owned(),
                text,
            );
        }
        if let Err(error) = self.persist() {
            for (destination, source) in moves {
                let text = self
                    .map
                    .remove(destination.to_str().expect("UTF-8 note destination"))
                    .expect("staged destination note");
                self.map.insert(source, text);
            }
            return Err(error);
        }
        Ok(())
    }

    fn verify_baseline(&self) -> std::io::Result<()> {
        self.check_loaded()?;
        match std::fs::read(&self.file) {
            Ok(bytes) if self.baseline.as_deref() == Some(bytes.as_slice()) => Ok(()),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && self.baseline.is_none() =>
            {
                Ok(())
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Err(std::io::Error::other(
                "备注库已被外部修改；未覆盖。请保留编辑内容，修复备注库后重新打开",
            )),
        }
    }

    fn check_loaded(&self) -> std::io::Result<()> {
        if let Some(error) = &self.load_error {
            return Err(std::io::Error::other(format!(
                "备注库无法安全载入，未覆盖；请修复后重新打开：{error}"
            )));
        }
        Ok(())
    }

    fn persist(&mut self) -> std::io::Result<()> {
        self.check_loaded()?;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(&self.map)?;
        if let Some(baseline) = &self.baseline {
            crate::file_io::atomic_write_text(&self.file, &text, Some(baseline))?;
        } else {
            crate::file_io::atomic_create_text(&self.file, &text)?;
        }
        self.baseline = Some(text.into_bytes());
        Ok(())
    }
}

fn store_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".filemindmap")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebasing_a_moved_directory_preserves_descendant_notes_and_unrelated_paths() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("child.md"), "file bytes").unwrap();
        let unrelated = directory.path().join("old-neighbor.md");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "directory note".into()).unwrap();
        notes
            .set(&old.join("child.md"), "child note 中文".into())
            .unwrap();
        notes.set(&unrelated, "unrelated note".into()).unwrap();
        std::fs::rename(&old, &new).unwrap();

        notes.rebase(&old, &new).unwrap();

        assert_eq!(notes.get(&old), None);
        assert_eq!(notes.get(&old.join("child.md")), None);
        assert_eq!(notes.get(&new), Some("directory note"));
        assert_eq!(notes.get(&new.join("child.md")), Some("child note 中文"));
        assert_eq!(notes.get(&unrelated), Some("unrelated note"));
        let restored = Notes::from_file(store);
        assert_eq!(restored.get(&new.join("child.md")), Some("child note 中文"));
        assert_eq!(restored.get(&old.join("child.md")), None);
        assert_eq!(
            std::fs::read_to_string(new.join("child.md")).unwrap(),
            "file bytes"
        );
    }

    #[cfg(unix)]
    #[test]
    fn closed_destination_note_alias_rejects_persisted_subtree_migration_without_rewriting_store() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        let alias = directory.path().join("alias");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("child.md"), "child bytes").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "source directory note".into()).unwrap();
        notes
            .set(&old.join("child.md"), "source child note".into())
            .unwrap();
        notes
            .set(&alias.join("child.md"), "closed alias note".into())
            .unwrap();
        std::fs::rename(&old, &new).unwrap();
        std::os::unix::fs::symlink(&new, &alias).unwrap();
        let original = std::fs::read(&store).unwrap();

        assert_eq!(
            notes.rebase(&old, &new).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );

        assert_eq!(std::fs::read(&store).unwrap(), original);
        assert_eq!(notes.get(&old), Some("source directory note"));
        assert_eq!(notes.get(&old.join("child.md")), Some("source child note"));
        assert_eq!(
            notes.get(&alias.join("child.md")),
            Some("closed alias note")
        );
        assert_eq!(notes.get(&new), None);
        assert_eq!(notes.get(&new.join("child.md")), None);
        assert_eq!(
            std::fs::read_to_string(new.join("child.md")).unwrap(),
            "child bytes"
        );
    }

    #[test]
    fn occupied_descendant_note_rejects_the_whole_migration_without_rewriting_store() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "directory note".into()).unwrap();
        notes
            .set(&old.join("child.md"), "source note".into())
            .unwrap();
        notes
            .set(&new.join("child.md"), "destination note".into())
            .unwrap();
        let original = std::fs::read(&store).unwrap();

        assert_eq!(
            notes.rebase(&old, &new).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );

        assert_eq!(notes.get(&old), Some("directory note"));
        assert_eq!(notes.get(&old.join("child.md")), Some("source note"));
        assert_eq!(notes.get(&new), None);
        assert_eq!(notes.get(&new.join("child.md")), Some("destination note"));
        assert_eq!(std::fs::read(&store).unwrap(), original);
    }

    #[test]
    fn failed_rebase_preserves_every_original_note_and_exact_store_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "directory note".into()).unwrap();
        notes
            .set(&old.join("child.md"), "unsaved association".into())
            .unwrap();
        let original = std::fs::read(&store).unwrap();
        let permissions = std::fs::metadata(&store).unwrap().permissions();
        let mut readonly = permissions.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&store, readonly).unwrap();

        assert!(notes.rebase(&old, &new).is_err());

        assert_eq!(notes.get(&old), Some("directory note"));
        assert_eq!(
            notes.get(&old.join("child.md")),
            Some("unsaved association")
        );
        assert_eq!(notes.get(&new), None);
        assert_eq!(std::fs::read(&store).unwrap(), original);
        std::fs::set_permissions(&store, permissions).unwrap();
        notes.rebase(&old, &new).unwrap();
        assert_eq!(
            Notes::from_file(store).get(&new.join("child.md")),
            Some("unsaved association")
        );
    }

    #[test]
    fn rebase_refuses_external_store_changes_without_overwriting_either_version() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&old, "loaded note".into()).unwrap();
        let external = format!("{{{:?}:\"external note\"}}", old.to_str().unwrap());
        std::fs::write(&store, external.as_bytes()).unwrap();

        assert!(notes.rebase(&old, &new).is_err());

        assert_eq!(notes.get(&old), Some("loaded note"));
        assert_eq!(notes.get(&new), None);
        assert_eq!(std::fs::read(&store).unwrap(), external.as_bytes());
    }

    #[test]
    fn malformed_store_cannot_be_overwritten_by_reassociation_or_note_editing() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let original = b"{\"old.md\": \"unclosed";
        std::fs::write(&store, original).unwrap();
        let mut notes = Notes::from_file(store.clone());

        assert!(
            notes
                .rebase(Path::new("old.md"), Path::new("new.md"))
                .is_err()
        );
        assert!(notes.set(Path::new("other.md"), "new text".into()).is_err());

        assert_eq!(std::fs::read(&store).unwrap(), original);
    }

    #[test]
    fn failed_clear_preserves_the_previously_saved_note() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let path = Path::new("document.md");
        let mut notes = Notes::from_file(store.clone());
        notes.set(path, "保留已有备注".to_owned()).unwrap();
        std::fs::remove_file(&store).unwrap();
        std::fs::create_dir(&store).unwrap();

        assert!(notes.set(path, String::new()).is_err());
        assert_eq!(notes.get(path), Some("保留已有备注"));
    }

    #[test]
    fn equivalent_source_spellings_cannot_merge_distinct_notes_during_rebase() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let old = directory.path().join("old");
        let new = directory.path().join("new");
        let plain = old.join("child.md");
        let dotted = old.join("./child.md");
        let mut notes = Notes::from_file(store.clone());
        notes.set(&plain, "plain path note".into()).unwrap();
        notes.set(&dotted, "dotted path note".into()).unwrap();
        let original = std::fs::read(&store).unwrap();

        assert!(notes.rebase(&old, &new).is_err());

        assert_eq!(notes.get(&plain), Some("plain path note"));
        assert_eq!(notes.get(&dotted), Some("dotted path note"));
        assert_eq!(std::fs::read(&store).unwrap(), original);
    }

    #[test]
    fn first_save_cannot_overwrite_a_store_created_after_loading() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = Notes::from_file(store.clone());
        let original = b"{\"other.md\":\"external note\"}";
        std::fs::write(&store, original).unwrap();

        assert!(notes.set(Path::new("new.md"), "new note".into()).is_err());

        assert_eq!(notes.get(Path::new("new.md")), None);
        assert_eq!(std::fs::read(&store).unwrap(), original);
    }
}

//! Session-only directory history. Destinations are loaded before a visit is committed.
use std::path::{Path, PathBuf};

pub enum Request {
    Open(PathBuf),
    Back,
    Forward,
}

pub struct Navigation {
    entries: Vec<PathBuf>,
    cursor: usize,
}

impl Navigation {
    /// `root` is the application's already resolved initial directory.
    pub fn new(root: PathBuf) -> Self {
        Self {
            entries: vec![root],
            cursor: 0,
        }
    }

    pub fn current(&self) -> &Path {
        &self.entries[self.cursor]
    }

    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Load before committing either a visit or a history traversal.
    ///
    /// A failed destination is not skipped: the cursor and current directory stay
    /// unchanged, so the caller can retain its workspace and display the error.
    /// `None` means an unavailable direction or a duplicate current directory.
    /// The loader must validate and prepare the destination without replacing the
    /// current workspace. Apply the returned value only after this call succeeds.
    pub fn navigate<T>(
        &mut self,
        request: Request,
        load: impl FnOnce(&Path) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let (destination, cursor) = match request {
            Request::Open(path) => (
                Some(
                    std::path::absolute(&path)
                        .map_err(|error| format!("{}: {error}", path.display()))?,
                ),
                self.cursor,
            ),
            Request::Back if self.can_back() => (None, self.cursor - 1),
            Request::Forward if self.can_forward() => (None, self.cursor + 1),
            Request::Back | Request::Forward => return Ok(None),
        };
        let target = destination.as_deref().unwrap_or(&self.entries[cursor]);
        let loaded = load(target)?;
        if target == self.current() && destination.is_some() {
            return Ok(None);
        }
        if let Some(destination) = destination {
            self.entries.truncate(self.cursor + 1);
            self.entries.push(destination);
            self.cursor += 1;
        } else {
            self.cursor = cursor;
        }
        Ok(Some(loaded))
    }

    /// Rebase confirmed associations only; this performs no filesystem operation.
    pub fn rebase(&mut self, old: &Path, new: &Path) {
        if old == new {
            return;
        }
        for entry in &mut self.entries {
            if let Ok(suffix) = entry.strip_prefix(old) {
                *entry = if suffix.as_os_str().is_empty() {
                    new.to_owned()
                } else {
                    new.join(suffix)
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Navigation, Request};
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Directories(PathBuf);

    impl Directories {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "filemindmap-navigation-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn directory(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Directories {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn load(path: &Path) -> Result<PathBuf, String> {
        fs::read_dir(path).map_err(|error| error.to_string())?;
        Ok(path.to_path_buf())
    }

    #[test]
    fn visits_can_return_and_revisit_without_appending_history() {
        let dirs = Directories::new();
        let first = dirs.directory("开始");
        let second = dirs.directory("第二 个目录");
        let mut navigation = Navigation::new(first.clone());
        assert_eq!(
            navigation
                .navigate(Request::Open(second.clone()), load)
                .unwrap(),
            Some(second.clone())
        );
        assert_eq!(navigation.current(), second);
        assert_eq!(
            navigation.navigate(Request::Back, load).unwrap(),
            Some(first.clone())
        );
        assert!(!navigation.can_back());
        assert_eq!(
            navigation.navigate(Request::Forward, load).unwrap(),
            Some(second)
        );
        assert!(!navigation.can_forward());
        assert_eq!(
            navigation.navigate(Request::Back, load).unwrap(),
            Some(first)
        );
        assert!(!navigation.can_back());
    }

    #[test]
    fn missing_history_destination_preserves_cursor_until_it_can_be_loaded() {
        let dirs = Directories::new();
        let first = dirs.directory("first");
        let second = dirs.directory("second");
        let mut navigation = Navigation::new(first.clone());
        navigation
            .navigate(Request::Open(second.clone()), load)
            .unwrap();
        fs::remove_dir(&first).unwrap();
        assert!(navigation.navigate(Request::Back, load).is_err());
        assert_eq!(navigation.current(), second);
        assert!(navigation.can_back());
        assert!(!navigation.can_forward());
        fs::create_dir(&first).unwrap();
        assert_eq!(
            navigation.navigate(Request::Back, load).unwrap(),
            Some(first.clone())
        );
        fs::remove_dir(&second).unwrap();
        assert!(navigation.navigate(Request::Forward, load).is_err());
        assert_eq!(navigation.current(), first);
        assert!(!navigation.can_back());
        assert!(navigation.can_forward());
        fs::create_dir(&second).unwrap();
        assert_eq!(
            navigation.navigate(Request::Forward, load).unwrap(),
            Some(second)
        );
    }

    #[test]
    fn only_a_successful_new_visit_discards_forward_history() {
        let dirs = Directories::new();
        let first = dirs.directory("first");
        let second = dirs.directory("second");
        let third = dirs.directory("third");
        let mut navigation = Navigation::new(first.clone());
        navigation
            .navigate(Request::Open(second.clone()), load)
            .unwrap();
        navigation.navigate(Request::Back, load).unwrap();
        let missing = dirs.0.join("missing");
        assert!(navigation.navigate(Request::Open(missing), load).is_err());
        let file = dirs.0.join("not a directory.txt");
        fs::write(&file, "text").unwrap();
        assert!(navigation.navigate(Request::Open(file), load).is_err());
        assert_eq!(navigation.current(), first);
        assert!(navigation.can_forward());
        assert_eq!(
            navigation
                .navigate(Request::Open(first.clone()), load)
                .unwrap(),
            None
        );
        assert_eq!(
            navigation.navigate(Request::Forward, load).unwrap(),
            Some(second)
        );
        navigation.navigate(Request::Back, load).unwrap();
        navigation
            .navigate(Request::Open(third.clone()), load)
            .unwrap();
        assert!(!navigation.can_forward());
        assert_eq!(
            navigation.navigate(Request::Back, load).unwrap(),
            Some(first)
        );
        assert_eq!(
            navigation.navigate(Request::Forward, load).unwrap(),
            Some(third)
        );
    }

    #[test]
    fn filesystem_root_and_relative_unicode_paths_are_navigable() {
        let dirs = Directories::new();
        let first = dirs.directory("目录 有空格 🗂");
        let root = first.ancestors().last().unwrap().to_path_buf();
        let mut navigation = Navigation::new(first.clone());
        assert_eq!(
            navigation
                .navigate(Request::Open(root.clone()), load)
                .unwrap(),
            Some(root.clone())
        );
        assert_eq!(navigation.current(), root);
        assert_eq!(
            navigation.navigate(Request::Back, load).unwrap(),
            Some(first)
        );
        let relative = PathBuf::from(".");
        let current_directory = std::env::current_dir().unwrap();
        assert_eq!(
            navigation.navigate(Request::Open(relative), load).unwrap(),
            Some(current_directory.clone())
        );
        assert_eq!(navigation.current(), current_directory);
    }

    #[test]
    fn confirmed_relocation_rebases_history_without_touching_sibling_prefixes() {
        let dirs = Directories::new();
        let original = dirs.directory("目录");
        let nested = dirs.directory("目录/深层");
        let sibling = dirs.directory("目录-sibling");
        let relocated = dirs.0.join("新目录");
        let mut navigation = Navigation::new(sibling.clone());
        navigation
            .navigate(Request::Open(original.clone()), load)
            .unwrap();
        navigation.navigate(Request::Open(nested), load).unwrap();
        navigation.navigate(Request::Back, load).unwrap();
        fs::rename(&original, &relocated).unwrap();
        navigation.rebase(&original, &relocated);
        assert_eq!(navigation.current(), relocated);
        assert_eq!(
            navigation.navigate(Request::Forward, load).unwrap(),
            Some(relocated.join("深层"))
        );
        navigation.navigate(Request::Back, load).unwrap();
        assert_eq!(
            navigation.navigate(Request::Back, load).unwrap(),
            Some(sibling)
        );
        assert!(!navigation.can_back());
    }

    #[test]
    fn reopening_a_deleted_current_directory_reports_the_destination_error() {
        let dirs = Directories::new();
        let current = dirs.directory("removed");
        let mut navigation = Navigation::new(current.clone());
        fs::remove_dir(&current).unwrap();
        assert!(
            navigation
                .navigate(Request::Open(current.clone()), load)
                .is_err()
        );
        assert_eq!(navigation.current(), current);
        assert!(!navigation.can_back());
        assert!(!navigation.can_forward());
    }
}

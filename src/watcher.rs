//! 文件系统监听：只在磁盘真正有变化时才让 UI 重扫对应目录。
//!
//! notify 在内部线程投递事件，这里做一层 debounce——编辑文件时常常是
//! 一串连续事件，攒够 300ms 才真正刷新一次。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use notify::{
    RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};

#[derive(Debug, PartialEq, Eq)]
pub struct RenamePair {
    pub old: PathBuf,
    pub new: PathBuf,
}

#[derive(Default, Debug)]
pub struct WatchChanges {
    pub dirty_dirs: Vec<PathBuf>,
    pub renames: Vec<RenamePair>,
    /// Original ordered Both pairs withheld from automatic migration.
    pub unresolved_renames: Vec<RenamePair>,
    pub uncertain_rename: bool,
}

impl WatchChanges {
    /// Adapt notify's evidence without inferring pairings from names, timing, or contents.
    pub fn from_event(event: &notify::Event) -> Self {
        let mut changes = Self::default();
        for path in &event.paths {
            if let Some(parent) = path.parent() {
                changes.dirty_dir(parent);
            }
            if path.is_dir() {
                changes.dirty_dir(path);
            }
        }
        if let notify::EventKind::Modify(ModifyKind::Name(mode)) = event.kind {
            if mode == RenameMode::Both
                && !event.need_rescan()
                && event.paths.len() == 2
                && event.paths[0] != event.paths[1]
            {
                changes.renames.push(RenamePair {
                    old: event.paths[0].clone(),
                    new: event.paths[1].clone(),
                });
            } else {
                changes.uncertain_rename = true;
            }
        }
        changes
    }

    /// Compose only unambiguous, ordered Both chains after the debounce window closes.
    /// Unresolved components retain their original evidence and require manual recovery.
    pub fn from_events(events: impl IntoIterator<Item = notify::Event>) -> Self {
        let events: Vec<_> = events.into_iter().collect();
        let mut changes = Self::default();
        let mut covered_halves = HashSet::new();
        let mut uncertain_events = Vec::new();
        let mut rescan = false;
        for event in &events {
            rescan |= event.need_rescan();
            let mut adapted = Self::from_event(event);
            if !adapted.renames.is_empty() {
                covered_halves.insert((
                    event.tracker(),
                    event.paths[0].as_path(),
                    RenameMode::From,
                ));
                covered_halves.insert((event.tracker(), event.paths[1].as_path(), RenameMode::To));
                // Linux MOVE_SELF also emits an untracked From for the watched source.
                // A complete Both with that exact source already supplies its destination.
                covered_halves.insert((None, event.paths[0].as_path(), RenameMode::From));
            } else if adapted.uncertain_rename {
                uncertain_events.push(event);
                adapted.uncertain_rename = false;
            }
            changes.append(adapted);
        }

        let mut uncertain_paths = Vec::new();
        let mut conflicting_trackers = HashSet::new();
        for event in uncertain_events {
            let covered = if let notify::EventKind::Modify(ModifyKind::Name(
                mode @ (RenameMode::From | RenameMode::To),
            )) = event.kind
                && event.paths.len() == 1
                && !event.need_rescan()
            {
                covered_halves.contains(&(event.tracker(), event.paths[0].as_path(), mode))
            } else {
                false
            };
            if !covered {
                changes.uncertain_rename = true;
                uncertain_paths.extend(event.paths.iter().map(PathBuf::as_path));
                if let Some(tracker) = event.tracker() {
                    conflicting_trackers.insert(tracker);
                }
            }
        }
        for &(tracker, path, _) in &covered_halves {
            if tracker.is_some_and(|tracker| conflicting_trackers.contains(&tracker)) {
                uncertain_paths.push(path);
            }
        }
        changes.uncertain_rename |= rescan;
        changes.compose_renames(&uncertain_paths, rescan);
        changes
    }

    fn compose_renames(&mut self, uncertain_paths: &[&Path], rescan: bool) {
        fn root(parents: &mut [usize], mut index: usize) -> usize {
            while parents[index] != index {
                parents[index] = parents[parents[index]];
                index = parents[index];
            }
            index
        }

        fn connect(parents: &mut [usize], left: usize, right: usize) {
            let left = root(parents, left);
            let right = root(parents, right);
            parents[left.max(right)] = left.min(right);
        }

        if self.renames.len() == 1 && uncertain_paths.is_empty() && !rescan {
            return;
        }

        let mut evidence = std::mem::take(&mut self.renames);
        if evidence.is_empty() {
            return;
        }
        let mut parents: Vec<_> = (0..evidence.len()).collect();
        let mut owners = HashMap::new();
        for (index, pair) in evidence.iter().enumerate() {
            for path in [&pair.old, &pair.new] {
                if let Some(&owner) = owners.get(path.as_path()) {
                    connect(&mut parents, index, owner);
                } else {
                    owners.insert(path.as_path(), index);
                }
            }
        }

        // A nested event cannot safely be applied independently of its parent move.
        let mut unsafe_edges = vec![false; evidence.len()];
        for (&path, &owner) in &owners {
            for ancestor in path.ancestors().skip(1) {
                if let Some(&ancestor_owner) = owners.get(ancestor) {
                    connect(&mut parents, owner, ancestor_owner);
                    unsafe_edges[owner] = true;
                    unsafe_edges[ancestor_owner] = true;
                }
            }
        }
        for (index, pair) in evidence.iter().enumerate() {
            // Revisited destinations include cycles, duplicate edges and merges.
            unsafe_edges[index] |= owners[pair.new.as_path()] != index
                || uncertain_paths.iter().any(|path| {
                    [&pair.old, &pair.new]
                        .iter()
                        .any(|endpoint| path.starts_with(endpoint) || endpoint.starts_with(path))
                });
        }
        drop(owners);
        let mut components = vec![Vec::new(); evidence.len()];
        for index in 0..evidence.len() {
            components[root(&mut parents, index)].push(index);
        }
        let mut unresolved = vec![false; evidence.len()];
        // Components are rooted at their earliest edge, retaining migration order.
        for component in components.iter().filter(|component| !component.is_empty()) {
            let first = component[0];
            let last = *component.last().unwrap();
            let mut endpoint = &evidence[first].old;
            let mut safe = !rescan;
            for &index in component {
                let pair = &evidence[index];
                safe &= !unsafe_edges[index] && pair.old == *endpoint;
                endpoint = &pair.new;
            }
            if safe && component.len() > 1 {
                // Reused intermediate paths must not disappear behind a composed pair.
                safe = component.iter().all(|&index| {
                    matches!(
                        std::fs::symlink_metadata(&evidence[index].old),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound
                    )
                }) && std::fs::symlink_metadata(endpoint)
                    .is_ok_and(|metadata| metadata.is_file() || metadata.is_dir());
            }
            if safe {
                self.renames.push(RenamePair {
                    old: std::mem::take(&mut evidence[first].old),
                    new: std::mem::take(&mut evidence[last].new),
                });
            } else {
                self.uncertain_rename = true;
                for &index in component {
                    unresolved[index] = true;
                }
            }
        }
        self.unresolved_renames.extend(
            evidence
                .into_iter()
                .enumerate()
                .filter_map(|(index, pair)| unresolved[index].then_some(pair)),
        );
    }

    fn dirty_dir(&mut self, path: &Path) {
        if !self.dirty_dirs.iter().any(|existing| existing == path) {
            self.dirty_dirs.push(path.to_owned());
        }
    }

    fn append(&mut self, other: Self) {
        for dir in other.dirty_dirs {
            self.dirty_dir(&dir);
        }
        self.renames.extend(other.renames);
        self.unresolved_renames.extend(other.unresolved_renames);
        self.uncertain_rename |= other.uncertain_rename;
    }
}

pub struct DirWatcher {
    // 必须持有，drop 掉监听就停了
    _watcher: notify::RecommendedWatcher,
    rx: Receiver<notify::Result<notify::Event>>,
    pending: Vec<notify::Event>,
    first_event: Option<Instant>,
    last_event: Option<Instant>,
    context: Arc<OnceLock<eframe::egui::Context>>,
}

impl DirWatcher {
    pub fn new(root: &Path) -> Option<Self> {
        let (tx, rx) = channel();
        let context = Arc::new(OnceLock::<eframe::egui::Context>::new());
        let callback_context = Arc::clone(&context);
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
            if let Some(ctx) = callback_context.get() {
                ctx.request_repaint();
            }
        })
        .ok()?;
        watcher.watch(root, RecursiveMode::Recursive).ok()?;
        Some(Self {
            _watcher: watcher,
            rx,
            pending: Vec::new(),
            first_event: None,
            last_event: None,
            context,
        })
    }

    pub fn attach_context(&self, ctx: &eframe::egui::Context) {
        self.context.get_or_init(|| {
            ctx.request_repaint();
            ctx.clone()
        });
    }

    /// Debounce refresh work, flushing sustained activity at least once per batch age limit.
    pub fn poll_changes(&mut self, debounce: Duration) -> WatchChanges {
        while let Ok(res) = self.rx.try_recv() {
            let Ok(event) = res else { continue };
            let now = Instant::now();
            if self
                .first_event
                .is_some_and(|first| now.duration_since(first) >= MAX_BATCH_AGE)
            {
                let ready = std::mem::take(&mut self.pending);
                // Seed the next batch so pending() keeps the UI polling a busy channel.
                self.pending.push(event);
                self.first_event = Some(now);
                self.last_event = Some(now);
                return WatchChanges::from_events(ready);
            }
            self.first_event.get_or_insert(now);
            self.last_event = Some(now);
            self.pending.push(event);
        }
        match (self.first_event, self.last_event) {
            (Some(first), Some(last))
                if last.elapsed() >= debounce || first.elapsed() >= MAX_BATCH_AGE =>
            {
                self.first_event = None;
                self.last_event = None;
                WatchChanges::from_events(std::mem::take(&mut self.pending))
            }
            _ => WatchChanges::default(),
        }
    }

    /// 还有没消化的变更吗（用于安排下一帧重绘）。
    pub fn pending(&self) -> bool {
        !self.pending.is_empty() || self.last_event.is_some()
    }
}

pub const DEBOUNCE: Duration = Duration::from_millis(300);
const MAX_BATCH_AGE: Duration = Duration::from_secs(1);

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{
        Event, EventKind,
        event::{CreateKind, DataChange, RemoveKind},
    };

    fn linux_rename_events(old: &Path, new: &Path, cookie: usize) -> [Event; 3] {
        [
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From)))
                .add_path(old.to_owned())
                .set_tracker(cookie),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To)))
                .add_path(new.to_owned())
                .set_tracker(cookie),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(old.to_owned())
                .add_path(new.to_owned())
                .set_tracker(cookie),
        ]
    }

    #[test]
    fn real_filesystem_move_wakes_the_attached_context_and_flushes_dirty_directories() {
        use std::sync::mpsc;
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("old.md");
        let new = directory.path().join("new.md");
        std::fs::write(&old, "file bytes").unwrap();
        let mut watcher = DirWatcher::new(directory.path()).expect("real filesystem watcher");
        let ctx = eframe::egui::Context::default();
        let (tx, rx) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = tx.send(());
        });
        watcher.attach_context(&ctx);
        for _ in 0..3 {
            let mut output = ctx.run_ui(Default::default(), |_| {});
            output.textures_delta.clear();
        }
        while rx.try_recv().is_ok() {}

        std::fs::rename(&old, &new).unwrap();

        rx.recv_timeout(Duration::from_secs(3))
            .expect("filesystem event must wake an idle UI");
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let changes = watcher.poll_changes(Duration::from_millis(25));
            if changes.dirty_dirs.iter().any(|dir| dir == directory.path()) {
                #[cfg(target_os = "linux")]
                assert!(!changes.renames.is_empty(), "{changes:?}");
                for pair in changes.renames {
                    assert_eq!(
                        pair,
                        RenamePair {
                            old: old.clone(),
                            new: new.clone()
                        }
                    );
                }
                break;
            }
            assert!(
                Instant::now() < deadline,
                "move must retain directory refresh work"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "file bytes");
        assert!(!old.exists());
    }

    #[test]
    fn continuous_real_writes_flush_without_waiting_for_the_quiet_window() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("busy.md");
        std::fs::write(&file, "initial bytes").unwrap();
        let mut watcher = DirWatcher::new(directory.path()).expect("real filesystem watcher");
        let deadline = Instant::now() + Duration::from_secs(3);

        loop {
            std::fs::write(&file, "updated bytes").unwrap();
            let changes = watcher.poll_changes(Duration::from_secs(10));
            if changes
                .dirty_dirs
                .iter()
                .any(|path| path == directory.path())
            {
                assert!(changes.renames.is_empty());
                assert!(!changes.uncertain_rename);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "continuous writes must refresh before a quiet debounce interval"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_real_file_and_directory_moves_migrate_persisted_associations() {
        for is_directory in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("workspace");
            std::fs::create_dir(&root).unwrap();
            let old = root.join("old");
            let new = root.join("new");
            let old_note = if is_directory {
                std::fs::create_dir_all(old.join("sub")).unwrap();
                old.join("sub/child.md")
            } else {
                old.clone()
            };
            let new_note = if is_directory {
                new.join("sub/child.md")
            } else {
                new.clone()
            };
            std::fs::write(&old_note, "original file").unwrap();
            let store = directory.path().join("notes.json");
            let mut notes = crate::notes::Notes::from_file(store.clone());
            notes.set(&old_note, "saved note".into()).unwrap();
            let mut editors = crate::editor::Editors::new();
            let mut workspace = crate::workspace::Workspace::default();
            let mut watcher = DirWatcher::new(&root).expect("real Linux filesystem watcher");
            std::fs::rename(&old, &new).unwrap();

            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let changes = watcher.poll_changes(Duration::from_millis(25));
                if !changes.renames.is_empty() {
                    assert!(!changes.uncertain_rename, "{changes:?}");
                    assert_eq!(
                        changes.renames,
                        vec![RenamePair {
                            old: old.clone(),
                            new: new.clone(),
                        }]
                    );
                    for pair in changes.renames {
                        crate::relocation::reassociate(
                            &pair.old,
                            &pair.new,
                            &mut notes,
                            &mut editors,
                            &mut workspace,
                        )
                        .unwrap();
                    }
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "Linux move must return a nonempty reliable rename: {changes:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            let saved = crate::notes::Notes::from_file(store);
            assert_eq!(saved.get(&new_note), Some("saved note"));
            assert_eq!(saved.get(&old_note), None);
            assert_eq!(std::fs::read_to_string(new_note).unwrap(), "original file");
            assert!(!old.exists());
        }
    }

    #[test]
    fn ordered_both_rename_keeps_evidence_and_both_dirty_parents() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("before/old");
        let new = directory.path().join("after/new");
        std::fs::create_dir_all(&new).unwrap();
        let event = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(old.clone())
            .add_path(new.clone());

        let changes = WatchChanges::from_event(&event);

        assert_eq!(
            changes.renames,
            vec![RenamePair {
                old: old.clone(),
                new: new.clone()
            }]
        );
        assert_eq!(
            changes.dirty_dirs,
            vec![old.parent().unwrap(), new.parent().unwrap(), new.as_path()]
        );
        assert!(!changes.uncertain_rename);
    }

    #[test]
    fn ordered_both_chain_reaches_the_real_final_file_in_one_batch() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("a.md");
        let middle = directory.path().join("b.md");
        let final_path = directory.path().join("c.md");
        std::fs::write(&old, "original file").unwrap();
        std::fs::rename(&old, &middle).unwrap();
        let first = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(old.clone())
            .add_path(middle.clone());
        std::fs::rename(&middle, &final_path).unwrap();
        let second = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(middle)
            .add_path(final_path.clone());

        let changes = WatchChanges::from_events([first, second]);

        assert_eq!(
            changes.renames,
            vec![RenamePair {
                old: old.clone(),
                new: final_path.clone(),
            }]
        );
        assert!(!changes.uncertain_rename);
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(final_path).unwrap(),
            "original file"
        );
    }

    #[test]
    fn linux_cookie_halves_do_not_override_a_complete_both_chain() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("a.md");
        let middle = directory.path().join("b.md");
        let final_path = directory.path().join("c.md");
        std::fs::write(&old, "original file").unwrap();
        std::fs::rename(&old, &middle).unwrap();
        std::fs::rename(&middle, &final_path).unwrap();
        let events = linux_rename_events(&old, &middle, 41)
            .into_iter()
            .chain(linux_rename_events(&middle, &final_path, 42));

        let changes = WatchChanges::from_events(events);

        assert_eq!(
            changes.renames,
            vec![RenamePair {
                old,
                new: final_path.clone(),
            }]
        );
        assert!(!changes.uncertain_rename);
        assert!(changes.unresolved_renames.is_empty());
        assert_eq!(
            std::fs::read_to_string(final_path).unwrap(),
            "original file"
        );
    }

    #[test]
    fn interleaved_file_and_directory_chains_migrate_persisted_subtree_notes() {
        let directory = tempfile::tempdir().unwrap();
        let old_dir = directory.path().join("a");
        let middle_dir = directory.path().join("b");
        let final_dir = directory.path().join("c");
        let old_file = directory.path().join("x.md");
        let middle_file = directory.path().join("y.md");
        let final_file = directory.path().join("z.md");
        std::fs::create_dir_all(old_dir.join("sub")).unwrap();
        std::fs::write(old_dir.join("sub").join("child.md"), "nested file").unwrap();
        std::fs::write(&old_file, "independent file").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = crate::notes::Notes::from_file(store.clone());
        notes
            .set(&old_dir.join("sub"), "subdirectory note".into())
            .unwrap();
        notes
            .set(&old_dir.join("sub").join("child.md"), "child note".into())
            .unwrap();
        notes.set(&old_file, "independent note".into()).unwrap();
        let mut events = Vec::new();
        for (cookie, (old, new)) in [
            (&old_dir, &middle_dir),
            (&old_file, &middle_file),
            (&middle_dir, &final_dir),
            (&middle_file, &final_file),
        ]
        .into_iter()
        .enumerate()
        {
            std::fs::rename(old, new).unwrap();
            events.extend(linux_rename_events(old, new, cookie + 100));
            if old == &old_dir || old == &middle_dir {
                // Linux MOVE_SELF can additionally report the source without a cookie.
                events.push(
                    Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From)))
                        .add_path(old.clone()),
                );
            }
        }

        let changes = WatchChanges::from_events(events);

        assert_eq!(
            changes.renames,
            vec![
                RenamePair {
                    old: old_dir.clone(),
                    new: final_dir.clone(),
                },
                RenamePair {
                    old: old_file.clone(),
                    new: final_file.clone(),
                },
            ]
        );
        assert!(!changes.uncertain_rename);
        assert!(changes.unresolved_renames.is_empty());
        let mut editors = crate::editor::Editors::new();
        let mut workspace = crate::workspace::Workspace::default();
        for pair in changes.renames {
            crate::relocation::reassociate(
                &pair.old,
                &pair.new,
                &mut notes,
                &mut editors,
                &mut workspace,
            )
            .unwrap();
        }
        let saved = crate::notes::Notes::from_file(store);
        assert_eq!(saved.get(&final_dir.join("sub")), Some("subdirectory note"));
        assert_eq!(
            saved.get(&final_dir.join("sub").join("child.md")),
            Some("child note")
        );
        assert_eq!(saved.get(&final_file), Some("independent note"));
        assert_eq!(saved.get(&old_dir.join("sub")), None);
        assert_eq!(saved.get(&old_dir.join("sub").join("child.md")), None);
        assert_eq!(saved.get(&old_file), None);
        assert_eq!(
            std::fs::read_to_string(final_dir.join("sub").join("child.md")).unwrap(),
            "nested file"
        );
        assert_eq!(
            std::fs::read_to_string(final_file).unwrap(),
            "independent file"
        );
    }

    #[test]
    fn overlapping_subtree_events_preserve_notes_but_do_not_block_an_independent_chain() {
        let directory = tempfile::tempdir().unwrap();
        let old_dir = directory.path().join("a");
        let middle_dir = directory.path().join("b");
        let final_dir = directory.path().join("c");
        let old_child = middle_dir.join("sub/child.md");
        let new_child = middle_dir.join("sub/renamed.md");
        let old_file = directory.path().join("x.md");
        let middle_file = directory.path().join("y.md");
        let final_file = directory.path().join("z.md");
        std::fs::create_dir_all(old_dir.join("sub")).unwrap();
        std::fs::write(old_dir.join("sub/child.md"), "nested file").unwrap();
        std::fs::write(&old_file, "independent file").unwrap();
        let store = directory.path().join("notes.json");
        let mut notes = crate::notes::Notes::from_file(store.clone());
        notes
            .set(&old_dir.join("sub/child.md"), "child note".into())
            .unwrap();
        notes.set(&old_file, "independent note".into()).unwrap();
        let mut events = Vec::new();
        for (old, new) in [
            (&old_dir, &middle_dir),
            (&old_file, &middle_file),
            (&old_child, &new_child),
            (&middle_file, &final_file),
            (&middle_dir, &final_dir),
        ] {
            std::fs::rename(old, new).unwrap();
            events.push(
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                    .add_path(old.clone())
                    .add_path(new.clone()),
            );
        }

        let changes = WatchChanges::from_events(events);

        assert!(changes.uncertain_rename);
        assert_eq!(
            changes.renames,
            vec![RenamePair {
                old: old_file,
                new: final_file.clone(),
            }]
        );
        assert_eq!(
            changes.unresolved_renames,
            vec![
                RenamePair {
                    old: old_dir.clone(),
                    new: middle_dir.clone(),
                },
                RenamePair {
                    old: old_child,
                    new: new_child,
                },
                RenamePair {
                    old: middle_dir,
                    new: final_dir.clone(),
                },
            ]
        );
        let mut editors = crate::editor::Editors::new();
        let mut workspace = crate::workspace::Workspace::default();
        for pair in changes.renames {
            crate::relocation::reassociate(
                &pair.old,
                &pair.new,
                &mut notes,
                &mut editors,
                &mut workspace,
            )
            .unwrap();
        }
        let saved = crate::notes::Notes::from_file(store);
        assert_eq!(saved.get(&old_dir.join("sub/child.md")), Some("child note"));
        assert_eq!(saved.get(&final_dir.join("sub/renamed.md")), None);
        assert_eq!(saved.get(&final_file), Some("independent note"));
        assert_eq!(
            std::fs::read_to_string(final_dir.join("sub/renamed.md")).unwrap(),
            "nested file"
        );
    }

    #[test]
    fn ambiguous_histories_preserve_their_ordered_evidence_and_files() {
        struct Case {
            name: &'static str,
            initial: &'static [(&'static str, &'static str)],
            moves: &'static [(&'static str, &'static str)],
            events: &'static [(&'static str, &'static str)],
            recreated: Option<(&'static str, &'static str)>,
            final_files: &'static [(&'static str, &'static str)],
        }
        for case in [
            Case {
                name: "round trip",
                initial: &[("a", "first")],
                moves: &[("a", "b"), ("b", "a")],
                events: &[("a", "b"), ("b", "a")],
                recreated: None,
                final_files: &[("a", "first")],
            },
            Case {
                name: "swap",
                initial: &[("a", "first"), ("b", "second")],
                moves: &[("a", "temporary"), ("b", "a"), ("temporary", "b")],
                events: &[("a", "temporary"), ("b", "a"), ("temporary", "b")],
                recreated: None,
                final_files: &[("a", "second"), ("b", "first")],
            },
            Case {
                name: "reused source branch",
                initial: &[("a", "first"), ("other", "second")],
                moves: &[("a", "b"), ("other", "a"), ("a", "c")],
                events: &[("a", "b"), ("other", "a"), ("a", "c")],
                recreated: None,
                final_files: &[("b", "first"), ("c", "second")],
            },
            Case {
                name: "merged destination",
                initial: &[("a", "first"), ("b", "second")],
                moves: &[("a", "c"), ("b", "c")],
                events: &[("a", "c"), ("b", "c")],
                recreated: None,
                final_files: &[("c", "second")],
            },
            Case {
                name: "occupied intermediate",
                initial: &[("a", "first")],
                moves: &[("a", "b"), ("b", "c")],
                events: &[("a", "b"), ("b", "c")],
                recreated: Some(("b", "unrelated")),
                final_files: &[("b", "unrelated"), ("c", "first")],
            },
            Case {
                name: "duplicate",
                initial: &[("a", "first")],
                moves: &[("a", "b")],
                events: &[("a", "b"), ("a", "b")],
                recreated: None,
                final_files: &[("b", "first")],
            },
            Case {
                name: "out of order",
                initial: &[("a", "first")],
                moves: &[("a", "b"), ("b", "c")],
                events: &[("b", "c"), ("a", "b")],
                recreated: None,
                final_files: &[("c", "first")],
            },
        ] {
            let directory = tempfile::tempdir().unwrap();
            for &(name, contents) in case.initial {
                std::fs::write(directory.path().join(name), contents).unwrap();
            }
            for &(old, new) in case.moves {
                std::fs::rename(directory.path().join(old), directory.path().join(new)).unwrap();
            }
            if let Some((name, contents)) = case.recreated {
                std::fs::write(directory.path().join(name), contents).unwrap();
            }
            let events = case.events.iter().map(|&(old, new)| {
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                    .add_path(directory.path().join(old))
                    .add_path(directory.path().join(new))
            });

            let changes = WatchChanges::from_events(events);

            assert!(changes.renames.is_empty(), "{}", case.name);
            assert!(changes.uncertain_rename, "{}", case.name);
            assert_eq!(
                changes.unresolved_renames,
                case.events
                    .iter()
                    .map(|&(old, new)| RenamePair {
                        old: directory.path().join(old),
                        new: directory.path().join(new),
                    })
                    .collect::<Vec<_>>(),
                "{}",
                case.name
            );
            for &(name, contents) in case.final_files {
                assert_eq!(
                    std::fs::read_to_string(directory.path().join(name)).unwrap(),
                    contents,
                    "{}",
                    case.name
                );
            }
        }
    }

    #[test]
    fn unpaired_or_rescan_evidence_is_never_used_to_complete_a_chain() {
        use notify::event::Flag;
        for (related, rescan) in [(true, false), (false, false), (false, true)] {
            let directory = tempfile::tempdir().unwrap();
            let old = directory.path().join("a.md");
            let middle = directory.path().join("b.md");
            let final_path = directory.path().join("c.md");
            std::fs::write(&old, "original file").unwrap();
            std::fs::rename(&old, &middle).unwrap();
            std::fs::rename(&middle, &final_path).unwrap();
            let mut unpaired = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From)))
                .add_path(if related {
                    middle.clone()
                } else {
                    directory.path().join("unrelated.md")
                })
                .set_tracker(999);
            if rescan {
                unpaired.attrs.set_flag(Flag::Rescan);
            }
            let changes = WatchChanges::from_events([
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                    .add_path(old.clone())
                    .add_path(middle.clone()),
                unpaired,
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                    .add_path(middle.clone())
                    .add_path(final_path.clone()),
            ]);

            assert!(changes.uncertain_rename);
            if related || rescan {
                assert!(changes.renames.is_empty());
                assert_eq!(
                    changes.unresolved_renames,
                    vec![
                        RenamePair {
                            old: old.clone(),
                            new: middle.clone(),
                        },
                        RenamePair {
                            old: middle,
                            new: final_path.clone(),
                        },
                    ]
                );
            } else {
                assert_eq!(
                    changes.renames,
                    vec![RenamePair {
                        old: old.clone(),
                        new: final_path.clone(),
                    }]
                );
                assert!(changes.unresolved_renames.is_empty());
            }
            let unpaired_only = WatchChanges::from_events([
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From))).add_path(old),
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To)))
                    .add_path(final_path.clone()),
            ]);
            assert!(unpaired_only.renames.is_empty());
            assert!(unpaired_only.uncertain_rename);
            assert_eq!(
                std::fs::read_to_string(final_path).unwrap(),
                "original file"
            );
        }
    }

    #[test]
    fn uncovered_or_conflicting_cookie_halves_remain_uncertain() {
        for (name, mode, path, tracker, blocks_chain) in [
            ("different cookie", RenameMode::From, "b.md", Some(99), true),
            (
                "wrong source role",
                RenameMode::From,
                "c.md",
                Some(42),
                true,
            ),
            ("wrong target role", RenameMode::To, "b.md", Some(42), true),
            (
                "conflicting source",
                RenameMode::From,
                "other.md",
                Some(41),
                true,
            ),
            (
                "conflicting target",
                RenameMode::To,
                "other.md",
                Some(42),
                true,
            ),
            ("untracked target", RenameMode::To, "c.md", None, true),
            (
                "independent move",
                RenameMode::From,
                "other.md",
                Some(99),
                false,
            ),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let old = directory.path().join("a.md");
            let middle = directory.path().join("b.md");
            let final_path = directory.path().join("c.md");
            std::fs::write(&old, "original file").unwrap();
            std::fs::rename(&old, &middle).unwrap();
            std::fs::rename(&middle, &final_path).unwrap();
            let mut events: Vec<_> = linux_rename_events(&old, &middle, 41)
                .into_iter()
                .chain(linux_rename_events(&middle, &final_path, 42))
                .collect();
            let mut unpaired = Event::new(EventKind::Modify(ModifyKind::Name(mode)))
                .add_path(directory.path().join(path));
            if let Some(tracker) = tracker {
                unpaired = unpaired.set_tracker(tracker);
            }
            events.push(unpaired);

            let changes = WatchChanges::from_events(events);

            assert!(changes.uncertain_rename, "{name}");
            if blocks_chain {
                assert!(changes.renames.is_empty(), "{name}");
                assert_eq!(
                    changes.unresolved_renames,
                    vec![
                        RenamePair {
                            old,
                            new: middle.clone(),
                        },
                        RenamePair {
                            old: middle,
                            new: final_path.clone(),
                        },
                    ],
                    "{name}"
                );
            } else {
                assert_eq!(
                    changes.renames,
                    vec![RenamePair {
                        old,
                        new: final_path.clone(),
                    }],
                    "{name}"
                );
                assert!(changes.unresolved_renames.is_empty(), "{name}");
            }
            assert_eq!(
                std::fs::read_to_string(final_path).unwrap(),
                "original file"
            );
        }
    }

    #[test]
    fn composed_chain_cannot_overwrite_an_occupied_destination_note() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("a.md");
        let middle = directory.path().join("b.md");
        let final_path = directory.path().join("c.md");
        let store = directory.path().join("notes.json");
        let mut notes = crate::notes::Notes::from_file(store.clone());
        notes.set(&old, "source note".into()).unwrap();
        notes
            .set(&final_path, "occupied destination note".into())
            .unwrap();
        std::fs::write(&old, "original file").unwrap();
        let mut events = Vec::new();
        for (source, destination) in [(&old, &middle), (&middle, &final_path)] {
            std::fs::rename(source, destination).unwrap();
            events.push(
                Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                    .add_path(source.clone())
                    .add_path(destination.clone()),
            );
        }
        let changes = WatchChanges::from_events(events);
        assert_eq!(
            changes.renames,
            vec![RenamePair {
                old: old.clone(),
                new: final_path.clone(),
            }]
        );
        let mut editors = crate::editor::Editors::new();
        let mut workspace = crate::workspace::Workspace::default();

        for pair in changes.renames {
            assert!(
                crate::relocation::reassociate(
                    &pair.old,
                    &pair.new,
                    &mut notes,
                    &mut editors,
                    &mut workspace,
                )
                .is_err()
            );
        }

        let saved = crate::notes::Notes::from_file(store);
        assert_eq!(saved.get(&old), Some("source note"));
        assert_eq!(saved.get(&final_path), Some("occupied destination note"));
        assert_eq!(
            std::fs::read_to_string(final_path).unwrap(),
            "original file"
        );
    }

    #[test]
    fn incomplete_ambiguous_or_rescan_rename_never_fabricates_a_pair() {
        use notify::event::Flag;
        let old = PathBuf::from("/workspace/old");
        let new = PathBuf::from("/workspace/new");
        let mut events = vec![
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From))).add_path(old.clone()),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To))).add_path(new.clone()),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Any)))
                .add_path(old.clone())
                .add_path(new.clone()),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Other)))
                .add_path(old.clone())
                .add_path(new.clone()),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both))).add_path(old.clone()),
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(old.clone())
                .add_path(old.clone()),
        ];
        let mut rescan = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(old)
            .add_path(new);
        rescan.attrs.set_flag(Flag::Rescan);
        events.push(rescan);
        for event in events {
            let changes = WatchChanges::from_event(&event);
            assert!(changes.renames.is_empty(), "{event:?}");
            assert!(changes.uncertain_rename, "{event:?}");
        }
    }

    #[test]
    fn writes_creations_and_deletions_are_not_reported_as_uncertain_moves() {
        for kind in [
            EventKind::Create(CreateKind::File),
            EventKind::Remove(RemoveKind::File),
            EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        ] {
            let changes =
                WatchChanges::from_event(&Event::new(kind).add_path("/workspace/file.md".into()));
            assert_eq!(changes.dirty_dirs, vec![PathBuf::from("/workspace")]);
            assert!(changes.renames.is_empty());
            assert!(!changes.uncertain_rename);
        }
    }
}

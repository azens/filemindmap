//! 文件系统监听：只在磁盘真正有变化时才让 UI 重扫对应目录。
//!
//! notify 在内部线程投递事件，这里做一层 debounce——编辑文件时常常是
//! 一串连续事件，攒够 300ms 才真正刷新一次。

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

    fn dirty_dir(&mut self, path: &Path) {
        if !self.dirty_dirs.iter().any(|existing| existing == path) {
            self.dirty_dirs.push(path.to_owned());
        }
    }

    fn append(&mut self, other: Self) {
        for dir in other.dirty_dirs {
            self.dirty_dir(&dir);
        }
        for pair in other.renames {
            if !self.renames.contains(&pair) {
                self.renames.push(pair);
            }
        }
        self.uncertain_rename |= other.uncertain_rename;
    }
}

pub struct DirWatcher {
    // 必须持有，drop 掉监听就停了
    _watcher: notify::RecommendedWatcher,
    rx: Receiver<notify::Result<notify::Event>>,
    pending: WatchChanges,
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
            pending: WatchChanges::default(),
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

    /// Debounce refresh work and retain only explicit, ordered notify rename pairs.
    pub fn poll_changes(&mut self, debounce: Duration) -> WatchChanges {
        let mut got = false;
        while let Ok(res) = self.rx.try_recv() {
            let Ok(event) = res else { continue };
            self.pending.append(WatchChanges::from_event(&event));
            got = true;
        }
        if got {
            self.last_event = Some(Instant::now());
        }
        match self.last_event {
            Some(t) if t.elapsed() >= debounce => {
                self.last_event = None;
                std::mem::take(&mut self.pending)
            }
            _ => WatchChanges::default(),
        }
    }

    /// 还有没消化的变更吗（用于安排下一帧重绘）。
    pub fn pending(&self) -> bool {
        !self.pending.dirty_dirs.is_empty()
            || !self.pending.renames.is_empty()
            || self.pending.uncertain_rename
            || self.last_event.is_some()
    }
}

pub const DEBOUNCE: Duration = Duration::from_millis(300);

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{
        Event, EventKind,
        event::{CreateKind, DataChange, RemoveKind},
    };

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
            let changes = watcher.poll_changes(Duration::ZERO);
            if changes.dirty_dirs.iter().any(|dir| dir == directory.path()) {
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

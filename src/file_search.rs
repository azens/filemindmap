use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use walkdir::WalkDir;

use crate::tree::{self, ScanOpts};

const RESULT_LIMIT: usize = 100;
const UPDATE_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Debug)]
pub struct FileMatch {
    pub path: PathBuf,
    pub relative_path: String,
}

#[derive(Debug)]
pub struct SearchSnapshot {
    pub matches: Vec<FileMatch>,
    pub matched: usize,
    pub indexed: usize,
    pub complete: bool,
    pub skipped: usize,
}

pub enum SearchUpdate {
    Snapshot(SearchSnapshot),
    Opened(Result<tree::RevealPlan, String>),
    Failed(String),
}

/// Lookup updates obey latest-request-wins semantics, including pending reveals.
pub trait FileLookup {
    /// Replace the query and invalidate obsolete query/reveal updates.
    fn query(&mut self, text: &str) -> Result<(), String>;
    /// Request a reveal, superseding earlier requests.
    fn reveal(&mut self, path: PathBuf) -> Result<(), String>;
    /// Return a current-request update without waiting for background work.
    fn poll(&mut self) -> Option<SearchUpdate>;
}

enum Action {
    Query,
    Reveal(PathBuf),
}

#[derive(Default)]
struct Mailbox {
    text: Option<String>,
    request: Option<(u64, Action)>,
    snapshot: Option<(u64, SearchSnapshot)>,
    event: Option<(u64, SearchUpdate)>,
}

struct Shared {
    generation: AtomicU64,
    cancelled: AtomicBool,
    alive: AtomicBool,
    mailbox: Mutex<Mailbox>,
    wake: Condvar,
}

impl Shared {
    fn current(&self, generation: u64) -> bool {
        !self.cancelled.load(Ordering::Relaxed)
            && self.generation.load(Ordering::Relaxed) == generation
    }

    fn snapshot(&self, generation: u64, snapshot: SearchSnapshot, ctx: &egui::Context) {
        let mut mailbox = self.mailbox.lock().unwrap();
        if self.current(generation) {
            mailbox.snapshot = Some((generation, snapshot));
            drop(mailbox);
            ctx.request_repaint();
        }
    }

    fn event(&self, generation: u64, event: SearchUpdate, ctx: &egui::Context) {
        let mut mailbox = self.mailbox.lock().unwrap();
        if self.current(generation) {
            mailbox.event = Some((generation, event));
            drop(mailbox);
            ctx.request_repaint();
        }
    }
}

pub struct FileSearch {
    shared: Arc<Shared>,
    failure_reported: bool,
}

impl FileSearch {
    pub fn start(root: PathBuf, opts: ScanOpts, ctx: egui::Context) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            mailbox: Mutex::new(Mailbox::default()),
            wake: Condvar::new(),
        });
        let worker_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name(String::from("file-search"))
            .spawn(move || {
                let _status = WorkerStatus(&worker_shared, &ctx);
                search_worker(&root, opts, &ctx, &worker_shared);
            })
            .map_err(|error| format!("无法启动文件搜索: {error}"))?;
        Ok(Self {
            shared,
            failure_reported: false,
        })
    }

    fn request(&mut self, action: Action, text: Option<&str>) -> Result<(), String> {
        let mut mailbox = self.shared.mailbox.lock().unwrap();
        if !self.shared.alive.load(Ordering::Acquire) {
            return Err(String::from("文件搜索后台线程已停止"));
        }
        if let Some(text) = text {
            mailbox.text = Some(text.to_owned());
        }
        let generation = self.shared.generation.fetch_add(1, Ordering::Relaxed) + 1;
        mailbox.request = Some((generation, action));
        mailbox.snapshot = None;
        mailbox.event = None;
        drop(mailbox);
        self.shared.wake.notify_one();
        Ok(())
    }
}

impl FileLookup for FileSearch {
    fn query(&mut self, text: &str) -> Result<(), String> {
        self.request(Action::Query, Some(text))
    }

    fn reveal(&mut self, path: PathBuf) -> Result<(), String> {
        self.request(Action::Reveal(path), None)
    }

    fn poll(&mut self) -> Option<SearchUpdate> {
        let mut mailbox = self.shared.mailbox.lock().unwrap();
        let generation = self.shared.generation.load(Ordering::Relaxed);
        if let Some((snapshot_generation, snapshot)) = mailbox.snapshot.take()
            && snapshot_generation == generation
        {
            return Some(SearchUpdate::Snapshot(snapshot));
        }
        if let Some((event_generation, event)) = mailbox.event.take()
            && event_generation == generation
        {
            if matches!(event, SearchUpdate::Failed(_)) {
                self.failure_reported = true;
            }
            return Some(event);
        }
        if !self.shared.alive.load(Ordering::Acquire) && !self.failure_reported {
            self.failure_reported = true;
            return Some(SearchUpdate::Failed(String::from("文件搜索后台线程已停止")));
        }
        None
    }
}

impl Drop for FileSearch {
    fn drop(&mut self) {
        let _mailbox = self.shared.mailbox.lock().unwrap();
        self.shared.cancelled.store(true, Ordering::Relaxed);
        self.shared.wake.notify_one();
    }
}

struct WorkerStatus<'a>(&'a Shared, &'a egui::Context);

impl Drop for WorkerStatus<'_> {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::Release);
        self.1.request_repaint();
    }
}

struct IndexedFile {
    path: PathBuf,
    relative_path: String,
    filename_start: usize,
    relative_lower: String,
}

#[derive(Default)]
struct Matches {
    positions: Vec<(u8, usize)>,
    count: usize,
}

impl Matches {
    fn add(&mut self, files: &[IndexedFile], position: usize, query: &str) {
        let file = &files[position];
        let filename = &file.relative_lower[file.filename_start..];
        let rank = if query.is_empty() || filename == query {
            0
        } else if filename.starts_with(query) {
            1
        } else if filename.contains(query) {
            2
        } else if file.relative_lower.contains(query) {
            3
        } else {
            return;
        };
        self.count += 1;
        let insertion = self.positions.binary_search_by(|&(other_rank, other)| {
            other_rank
                .cmp(&rank)
                .then_with(|| files[other].relative_lower.cmp(&file.relative_lower))
                .then_with(|| files[other].relative_path.cmp(&file.relative_path))
        });
        let insertion = insertion.unwrap_or_else(|position| position);
        if insertion < RESULT_LIMIT {
            self.positions.insert(insertion, (rank, position));
            self.positions.truncate(RESULT_LIMIT);
        }
    }

    fn rebuild(
        &mut self,
        files: &[IndexedFile],
        query: &str,
        shared: &Shared,
        generation: u64,
    ) -> bool {
        self.positions.clear();
        self.count = 0;
        for position in 0..files.len() {
            if !shared.current(generation) {
                return false;
            }
            self.add(files, position, query);
        }
        true
    }

    fn snapshot(&self, files: &[IndexedFile], complete: bool, skipped: usize) -> SearchSnapshot {
        SearchSnapshot {
            matches: self
                .positions
                .iter()
                .map(|&(_, position)| FileMatch {
                    path: files[position].path.clone(),
                    relative_path: files[position].relative_path.clone(),
                })
                .collect(),
            matched: self.count,
            indexed: files.len(),
            complete,
            skipped,
        }
    }
}

fn search_worker(root: &Path, opts: ScanOpts, ctx: &egui::Context, shared: &Shared) {
    if !root.is_dir() {
        shared.event(
            shared.generation.load(Ordering::Relaxed),
            SearchUpdate::Failed(format!("无法搜索工作区目录: {}", root.display())),
            ctx,
        );
        return;
    }
    let mut walk = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            opts.show_hidden
                || entry.depth() == 0
                || !entry.file_name().to_string_lossy().starts_with('.')
        });
    let mut files = Vec::new();
    let mut matches = Matches::default();
    let mut query = String::new();
    let mut generation = 0;
    let mut complete = false;
    let mut skipped = 0;
    let mut dirty = true;
    let mut matches_valid = true;
    let mut last_update = Instant::now() - UPDATE_INTERVAL;
    loop {
        if shared.cancelled.load(Ordering::Relaxed) {
            return;
        }
        let request = {
            let mut mailbox = shared.mailbox.lock().unwrap();
            mailbox
                .request
                .take()
                .map(|(generation, action)| (generation, action, mailbox.text.take()))
        };
        if let Some((next_generation, action, next_query)) = request {
            generation = next_generation;
            if let Some(next_query) = next_query {
                let mut normalized = String::with_capacity(next_query.len());
                for character in next_query.chars() {
                    normalized.extend(
                        (if character == std::path::MAIN_SEPARATOR {
                            '/'
                        } else {
                            character
                        })
                        .to_lowercase(),
                    );
                }
                let next_query = normalized;
                if query != next_query {
                    query = next_query;
                    matches_valid = false;
                }
            }
            if let Action::Reveal(path) = action {
                let result =
                    tree::prepare_reveal(root, &path, opts, || !shared.current(generation));
                if !shared.current(generation) {
                    continue;
                }
                if result.is_err() {
                    files.retain(|file: &IndexedFile| file.path != path);
                    matches_valid = false;
                }
                shared.event(generation, SearchUpdate::Opened(result), ctx);
            }
            if !matches_valid {
                matches_valid = matches.rebuild(&files, &query, shared, generation);
                if !matches_valid {
                    continue;
                }
            }
            dirty = true;
            last_update = Instant::now() - UPDATE_INTERVAL;
        }
        for _ in 0..256 {
            if complete || !shared.current(generation) {
                break;
            }
            match walk.next() {
                Some(Ok(entry)) if entry.file_type().is_file() => {
                    let relative_path = entry
                        .path()
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/");
                    let relative_lower = relative_path.to_lowercase();
                    let filename_start =
                        relative_lower.rfind('/').map_or(0, |position| position + 1);
                    files.push(IndexedFile {
                        filename_start,
                        relative_lower,
                        path: entry.into_path(),
                        relative_path,
                    });
                    matches.add(&files, files.len() - 1, &query);
                    dirty = true;
                }
                Some(Ok(_)) => {}
                Some(Err(_)) => {
                    skipped += 1;
                    dirty = true;
                }
                None => {
                    complete = true;
                    dirty = true;
                }
            }
        }
        if !shared.current(generation) {
            continue;
        }
        if dirty && (complete || last_update.elapsed() >= UPDATE_INTERVAL) {
            shared.snapshot(generation, matches.snapshot(&files, complete, skipped), ctx);
            dirty = false;
            last_update = Instant::now();
        }
        if complete {
            let mut mailbox = shared.mailbox.lock().unwrap();
            while mailbox.request.is_none() && !shared.cancelled.load(Ordering::Relaxed) {
                mailbox = shared.wake.wait(mailbox).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn completed(search: &mut FileSearch) -> SearchSnapshot {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match search.poll() {
                Some(SearchUpdate::Snapshot(snapshot)) if snapshot.complete => return snapshot,
                Some(SearchUpdate::Snapshot(_)) | None => {}
                Some(SearchUpdate::Failed(error)) => panic!("search failed: {error}"),
                Some(SearchUpdate::Opened(_)) => panic!("unexpected reveal response"),
            }
            assert!(Instant::now() < deadline, "timed out waiting for search");
            std::thread::yield_now();
        }
    }

    #[test]
    fn query_finds_the_actual_chinese_file() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("目标.md");
        std::fs::write(&target, "# 目标文档\n").unwrap();
        std::fs::write(directory.path().join("alpha.md"), "# Alpha\n").unwrap();
        let mut search = FileSearch::start(
            directory.path().to_path_buf(),
            ScanOpts::default(),
            egui::Context::default(),
        )
        .unwrap();
        search.query("目标").unwrap();
        let snapshot = completed(&mut search);
        assert_eq!(snapshot.matches.len(), 1);
        assert_eq!(snapshot.matches[0].path, target);
        assert_eq!(snapshot.matches[0].relative_path, "目标.md");
        assert_eq!(snapshot.matched, 1);
        assert_eq!(snapshot.indexed, 2);
        assert_eq!(snapshot.skipped, 0);
        assert_eq!(std::fs::read_to_string(target).unwrap(), "# 目标文档\n");
    }

    #[test]
    fn hidden_descendants_are_excluded_but_a_dot_named_root_is_searchable() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(".workspace");
        std::fs::create_dir_all(root.join(".private")).unwrap();
        std::fs::write(root.join("visible.md"), "visible").unwrap();
        std::fs::write(root.join(".secret.md"), "hidden").unwrap();
        std::fs::write(root.join(".private/nested.md"), "hidden").unwrap();
        let mut search =
            FileSearch::start(root.clone(), ScanOpts::default(), egui::Context::default()).unwrap();
        let snapshot = completed(&mut search);
        assert_eq!(snapshot.indexed, 1);
        assert_eq!(snapshot.matched, 1);
        assert_eq!(snapshot.matches[0].path, root.join("visible.md"));
        assert_eq!(snapshot.skipped, 0);
    }

    #[test]
    fn show_hidden_includes_files_inside_hidden_directories() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join(".private")).unwrap();
        std::fs::write(directory.path().join(".private/target.md"), "nested").unwrap();
        std::fs::write(directory.path().join(".secret.md"), "hidden").unwrap();
        let mut search = FileSearch::start(
            directory.path().to_path_buf(),
            ScanOpts {
                show_hidden: true,
                ..ScanOpts::default()
            },
            egui::Context::default(),
        )
        .unwrap();
        let snapshot = completed(&mut search);
        assert_eq!(
            snapshot
                .matches
                .iter()
                .map(|file| file.relative_path.as_str())
                .collect::<Vec<_>>(),
            [".private/target.md", ".secret.md"],
        );
        assert_eq!(snapshot.indexed, 2);
        assert_eq!(snapshot.matched, 2);
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_neither_escape_the_root_nor_duplicate_regular_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("workspace");
        let outside = directory.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(root.join("actual.md"), "inside").unwrap();
        std::fs::write(outside.join("secret.md"), "outside").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked-directory")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.md"), root.join("linked-file.md")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let mut search =
            FileSearch::start(root.clone(), ScanOpts::default(), egui::Context::default()).unwrap();
        let snapshot = completed(&mut search);
        assert_eq!(snapshot.indexed, 1);
        assert_eq!(snapshot.matched, 1);
        assert_eq!(snapshot.matches[0].path, root.join("actual.md"));
        assert_eq!(snapshot.skipped, 0);
    }

    #[test]
    fn case_insensitive_filename_matches_rank_before_relative_path_matches() {
        let directory = tempfile::tempdir().unwrap();
        for relative in [
            "report.md/path-only.md",
            "z/REPORT.md",
            "c/my-report.md",
            "a/rePort.md",
        ] {
            let path = directory.path().join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, relative).unwrap();
        }
        let mut search = FileSearch::start(
            directory.path().to_path_buf(),
            ScanOpts::default(),
            egui::Context::default(),
        )
        .unwrap();
        search.query("REPORT.MD").unwrap();
        let snapshot = completed(&mut search);
        assert_eq!(
            snapshot
                .matches
                .iter()
                .map(|file| file.relative_path.as_str())
                .collect::<Vec<_>>(),
            [
                "a/rePort.md",
                "z/REPORT.md",
                "c/my-report.md",
                "report.md/path-only.md"
            ],
        );
        assert_eq!(snapshot.matched, 4);
        assert_eq!(snapshot.indexed, 4);
    }

    #[test]
    fn result_and_mindmap_limits_do_not_shrink_the_searchable_index() {
        let directory = tempfile::tempdir().unwrap();
        for number in 0..125 {
            std::fs::write(directory.path().join(format!("common-{number:03}.md")), "").unwrap();
        }
        let mut search = FileSearch::start(
            directory.path().to_path_buf(),
            ScanOpts {
                max_children: 1,
                ..ScanOpts::default()
            },
            egui::Context::default(),
        )
        .unwrap();
        search.query("common").unwrap();
        let all = completed(&mut search);
        assert_eq!(all.matches.len(), 100);
        assert_eq!(all.matches.first().unwrap().relative_path, "common-000.md");
        assert_eq!(all.matches.last().unwrap().relative_path, "common-099.md");
        assert_eq!(all.matched, 125);
        assert_eq!(all.indexed, 125);

        search.query("common-124").unwrap();
        let outside_display_limit = completed(&mut search);
        assert_eq!(outside_display_limit.matches.len(), 1);
        assert_eq!(
            outside_display_limit.matches[0].path,
            directory.path().join("common-124.md"),
        );
        assert_eq!(outside_display_limit.indexed, 125);
        assert_eq!(outside_display_limit.matched, 1);
    }

    #[test]
    fn latest_query_supersedes_previous_matches_and_an_earlier_reveal() {
        let directory = tempfile::tempdir().unwrap();
        let earlier = directory.path().join("earlier.md");
        let latest = directory.path().join("最新.md");
        std::fs::write(&earlier, "earlier").unwrap();
        std::fs::write(&latest, "latest").unwrap();
        let mut search = FileSearch::start(
            directory.path().to_path_buf(),
            ScanOpts::default(),
            egui::Context::default(),
        )
        .unwrap();
        search.query("earlier").unwrap();
        assert_eq!(completed(&mut search).matches[0].path, earlier);
        search.reveal(earlier).unwrap();
        for query in ["earlier", "missing", "最新", "earlier", "最新"] {
            search.query(query).unwrap();
        }
        let snapshot = completed(&mut search);
        assert_eq!(snapshot.matches.len(), 1);
        assert_eq!(snapshot.matches[0].path, latest);
        assert_eq!(snapshot.matched, 1);
    }

    #[test]
    fn revealing_a_deleted_target_reports_failure_and_removes_it_from_results() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("目标.md");
        std::fs::write(&target, "target").unwrap();
        std::fs::write(directory.path().join("other.md"), "other").unwrap();
        let mut search = FileSearch::start(
            directory.path().to_path_buf(),
            ScanOpts::default(),
            egui::Context::default(),
        )
        .unwrap();
        search.query("目标").unwrap();
        assert_eq!(completed(&mut search).matches[0].path, target);
        std::fs::remove_file(&target).unwrap();
        search.reveal(target).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut failure = false;
        let mut invalidated = false;
        while !failure || !invalidated {
            match search.poll() {
                Some(SearchUpdate::Opened(result)) => {
                    assert!(
                        result.is_err(),
                        "deleted file must not produce a reveal plan"
                    );
                    failure = true;
                }
                Some(SearchUpdate::Snapshot(snapshot)) if snapshot.complete => {
                    assert!(snapshot.matches.is_empty());
                    assert_eq!(snapshot.matched, 0);
                    assert_eq!(snapshot.indexed, 1);
                    invalidated = true;
                }
                Some(SearchUpdate::Failed(error)) => panic!("search failed: {error}"),
                Some(SearchUpdate::Snapshot(_)) | None => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out invalidating deleted target"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn reveal_returns_the_actual_plan_without_canonicalizing_lexical_paths() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("anchor")).unwrap();
        std::fs::create_dir(directory.path().join("workspace")).unwrap();
        let root = directory.path().join("anchor/../workspace");
        let target = root.join("目标.md");
        std::fs::write(&target, "unchanged").unwrap();
        let mut search =
            FileSearch::start(root, ScanOpts::default(), egui::Context::default()).unwrap();
        search.query("目标").unwrap();
        let snapshot = completed(&mut search);
        assert_eq!(snapshot.matches[0].path.as_os_str(), target.as_os_str());
        search.reveal(snapshot.matches[0].path.clone()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match search.poll() {
                Some(SearchUpdate::Opened(result)) => {
                    let plan = result.unwrap();
                    assert_eq!(plan.path().as_os_str(), target.as_os_str());
                    break;
                }
                Some(SearchUpdate::Failed(error)) => panic!("search failed: {error}"),
                Some(SearchUpdate::Snapshot(_)) | None => {}
            }
            assert!(
                Instant::now() < deadline,
                "timed out preparing actual reveal plan"
            );
            std::thread::yield_now();
        }
        assert_eq!(std::fs::read_to_string(target).unwrap(), "unchanged");
    }

    #[test]
    fn cancelling_a_search_and_reopening_another_root_does_not_return_old_targets() {
        let directory = tempfile::tempdir().unwrap();
        let first_root = directory.path().join("first");
        let next_root = directory.path().join("next");
        std::fs::create_dir(&first_root).unwrap();
        std::fs::create_dir(&next_root).unwrap();
        std::fs::write(first_root.join("target-old.md"), "old").unwrap();
        std::fs::write(next_root.join("target-new.md"), "new").unwrap();
        let ctx = egui::Context::default();
        let mut first = FileSearch::start(first_root, ScanOpts::default(), ctx.clone()).unwrap();
        first.query("target").unwrap();
        drop(first);

        let mut reopened = FileSearch::start(next_root.clone(), ScanOpts::default(), ctx).unwrap();
        reopened.query("target").unwrap();
        let snapshot = completed(&mut reopened);
        assert_eq!(snapshot.matches.len(), 1);
        assert_eq!(snapshot.matches[0].path, next_root.join("target-new.md"));
        assert_eq!(snapshot.matched, 1);
        assert_eq!(snapshot.indexed, 1);
    }
}

//! 文件系统监听：只在磁盘真正有变化时才让 UI 重扫对应目录。
//!
//! notify 在内部线程投递事件，这里做一层 debounce——编辑文件时常常是
//! 一串连续事件，攒够 300ms 才真正刷新一次。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};

pub struct DirWatcher {
    // 必须持有，drop 掉监听就停了
    _watcher: notify::RecommendedWatcher,
    rx: Receiver<notify::Result<notify::Event>>,
    pending: Vec<PathBuf>,
    last_event: Option<Instant>,
}

impl DirWatcher {
    pub fn new(root: &Path) -> Option<Self> {
        let (tx, rx) = channel();
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })
        .ok()?;
        watcher.watch(root, RecursiveMode::Recursive).ok()?;
        Some(Self {
            _watcher: watcher,
            rx,
            pending: Vec::new(),
            last_event: None,
        })
    }

    /// 攒事件；安静了 `debounce` 之后一次性交出"需要重扫的目录"。
    pub fn poll(&mut self, debounce: Duration) -> Vec<PathBuf> {
        let mut got = false;
        while let Ok(res) = self.rx.try_recv() {
            let Ok(event) = res else { continue };
            for p in event.paths {
                // 路径本身如果是目录，它的父目录需要刷新（它被增删了）；
                // 如果是文件，它所在的目录需要刷新。
                // 无论路径本身是文件还是目录，需要刷新的都是它的父目录
                let dir = p.parent().map(Path::to_path_buf);
                if let Some(d) = dir
                    && !self.pending.contains(&d)
                {
                    self.pending.push(d);
                }
                got = true;
            }
        }

        if got {
            self.last_event = Some(Instant::now());
        }

        match self.last_event {
            Some(t) if t.elapsed() >= debounce => {
                self.last_event = None;
                std::mem::take(&mut self.pending)
            }
            _ => Vec::new(),
        }
    }

    /// 还有没消化的变更吗（用于安排下一帧重绘）。
    pub fn pending(&self) -> bool {
        !self.pending.is_empty() || self.last_event.is_some()
    }
}

pub const DEBOUNCE: Duration = Duration::from_millis(300);

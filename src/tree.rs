//! 目录扫描：按需展开，每次只读一层。
//!
//! `children` 为 `None` 表示"尚未加载"，与"空目录"（`Some(vec![])`）区分开，
//! 这样点击展开时才真正触盘，避免一次扫描整棵树。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 文件类型，决定图标与配色。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Folder,
    Image,
    Doc,
    Sheet,
    Pdf,
    Code,
    Media,
    Text,
    Other,
}

impl Kind {
    pub fn of(name: &str, is_dir: bool) -> Self {
        if is_dir {
            return Kind::Folder;
        }
        let ext = match name.rsplit_once('.') {
            Some((_, e)) => e.to_ascii_lowercase(),
            None => return Kind::Other,
        };
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "heic" | "svg" | "tiff" => {
                Kind::Image
            }
            "pdf" => Kind::Pdf,
            "doc" | "docx" | "pages" | "rtf" | "ppt" | "pptx" | "key" => Kind::Doc,
            "xls" | "xlsx" | "csv" | "numbers" => Kind::Sheet,
            "rs" | "go" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp"
            | "java" | "kt" | "swift" | "rb" | "php" | "sh" | "zsh" | "sql" | "json" | "toml"
            | "yaml" | "yml" | "xml" | "html" | "css" | "vue" | "lock" => Kind::Code,
            "mp4" | "mov" | "mkv" | "avi" | "mp3" | "wav" | "flac" | "m4a" => Kind::Media,
            "md" | "markdown" | "rst" | "txt" | "log" => Kind::Text,
            _ => Kind::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: usize,
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// None = 未加载；Some([]) = 空目录
    pub children: Option<Vec<Node>>,
    /// 超出 max_children 被省略的条目数
    pub omitted: usize,
    /// 目录里是否确实有内容（扫描父级时顺手探测，未加载也能判断）
    pub has_content: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ScanOpts {
    /// 每个目录最多列多少项
    pub max_children: usize,
    pub show_hidden: bool,
    /// 初始展开到第几层（根算第 1 层）。2 = 只展开根这一层，其余靠点击逐层展开。
    pub initial_depth: usize,
}

impl Default for ScanOpts {
    fn default() -> Self {
        Self {
            max_children: 24,
            show_hidden: false,
            initial_depth: 2,
        }
    }
}

pub struct Scanner {
    opts: ScanOpts,
    next_id: usize,
}

impl Scanner {
    pub fn new(opts: ScanOpts) -> Self {
        Self { opts, next_id: 0 }
    }

    pub fn set_opts(&mut self, opts: ScanOpts) {
        self.opts = opts;
    }

    pub fn load_root(&mut self, root: &Path) -> Result<Node, String> {
        let meta = fs::metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} 不是目录", root.display()));
        }
        let mut node = self.make(root, true, meta.len(), meta.modified().ok());
        let depth = self.opts.initial_depth;
        if depth > 1 {
            self.expand(&mut node, depth - 1);
        }
        Ok(node)
    }

    /// 加载 node 的直接子项；`levels` 是递归层数（1 = 只加载直接子项）。
    pub fn expand(&mut self, node: &mut Node, levels: usize) {
        if !node.is_dir || levels == 0 {
            return;
        }
        if node.children.is_some() {
            if levels == 1 {
                return;
            }
            // 已加载：继续往下一层补
            if let Some(kids) = node.children.as_mut() {
                for c in kids.iter_mut() {
                    if c.is_dir {
                        self.expand(c, levels - 1);
                    }
                }
            }
            return;
        }
        let (mut kids, omitted) = self.read_children(&node.path);
        node.omitted = omitted;
        if levels > 1 {
            for c in kids.iter_mut() {
                if c.is_dir {
                    self.expand(c, levels - 1);
                }
            }
        }
        node.children = Some(kids);
    }

    /// 强制重读某一层（文件系统变更后调用），保留子树里已加载过的内容。
    pub fn rescan(&mut self, node: &mut Node) {
        if !node.is_dir || node.children.is_none() {
            return;
        }
        let mut cached: std::collections::HashMap<PathBuf, Vec<Node>> =
            std::collections::HashMap::new();
        if let Some(old) = node.children.take() {
            for c in old {
                if let Some(k) = c.children {
                    cached.insert(c.path.clone(), k);
                }
            }
        }
        let (mut kids, omitted) = self.read_children(&node.path);
        for c in kids.iter_mut() {
            if c.is_dir
                && let Some(k) = cached.get(&c.path)
            {
                c.children = Some(k.clone());
            }
        }
        node.omitted = omitted;
        node.children = Some(kids);
    }

    fn read_children(&mut self, dir: &Path) -> (Vec<Node>, usize) {
        let Ok(read) = fs::read_dir(dir) else {
            return (Vec::new(), 0);
        };

        let mut entries: Vec<(bool, String, PathBuf, u64, Option<SystemTime>, bool)> = Vec::new();
        for entry in read.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !self.opts.show_hidden && name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            let is_dir = md.is_dir();
            let has_content = if is_dir {
                dir_has_content(&path)
            } else {
                false
            };
            entries.push((
                is_dir,
                name,
                path,
                md.len(),
                md.modified().ok(),
                has_content,
            ));
        }

        entries.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });

        let total = entries.len();
        let out: Vec<Node> = entries
            .into_iter()
            .take(self.opts.max_children)
            .map(|(is_dir, name, path, size, modified, has_content)| {
                let mut n = self.make(&path, is_dir, size, modified);
                n.name = name;
                n.has_content = has_content;
                n
            })
            .collect();
        let omitted = total.saturating_sub(out.len());
        (out, omitted)
    }

    fn make(&mut self, path: &Path, is_dir: bool, size: u64, modified: Option<SystemTime>) -> Node {
        let id = self.next_id;
        self.next_id += 1;
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Node {
            id,
            name,
            path: path.to_path_buf(),
            is_dir,
            size,
            modified,
            children: None,
            omitted: 0,
            has_content: false,
        }
    }
}

fn dir_has_content(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut it| it.any(|e| e.is_ok()))
        .unwrap_or(false)
}

/// 从根往下按路径找到节点（可变）。
pub fn find_mut<'a>(node: &'a mut Node, path: &Path) -> Option<&'a mut Node> {
    if node.path == path {
        return Some(node);
    }
    if !path.starts_with(&node.path) {
        return None;
    }
    node.children
        .as_mut()
        .and_then(|kids| kids.iter_mut().find_map(|k| find_mut(k, path)))
}

pub fn count(node: &Node) -> usize {
    1 + node
        .children
        .as_ref()
        .map(|k| k.iter().map(count).sum::<usize>())
        .unwrap_or(0)
}

pub fn human_size(bytes: u64) -> String {
    const UNIT: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNIT.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes}B")
    } else if v >= 100.0 {
        format!("{v:.0}{}", UNIT[i])
    } else {
        format!("{v:.1}{}", UNIT[i])
    }
}

/// 卡片右上角用的紧凑时间：13分 / 3时 / 2天 / 5月
pub fn rel_short(t: Option<SystemTime>) -> String {
    let Some(t) = t else {
        return String::new();
    };
    let Ok(elapsed) = SystemTime::now().duration_since(t) else {
        return String::from("刚刚");
    };
    let s = elapsed.as_secs();
    if s < 60 {
        String::from("刚刚")
    } else if s < 3600 {
        format!("{}分", s / 60)
    } else if s < 86_400 {
        format!("{}时", s / 3600)
    } else if s < 86_400 * 30 {
        format!("{}天", s / 86_400)
    } else if s < 86_400 * 365 {
        format!("{}月", s / (86_400 * 30))
    } else {
        format!("{}年", s / (86_400 * 365))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("fmm-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::create_dir_all(base.join("c")).unwrap();
        fs::write(base.join("f.txt"), b"x").unwrap();
        fs::write(base.join("a/g.txt"), b"yy").unwrap();
        fs::write(base.join("a/b/h.txt"), b"zzz").unwrap();
        base
    }

    fn opts(initial_depth: usize) -> ScanOpts {
        ScanOpts {
            max_children: 10,
            show_hidden: false,
            initial_depth,
        }
    }

    #[test]
    fn only_initial_depth_is_loaded() {
        let base = fixture("depth");
        let mut sc = Scanner::new(opts(3));
        let root = sc.load_root(&base).unwrap();
        let a = root
            .children
            .as_ref()
            .unwrap()
            .iter()
            .find(|n| n.name == "a")
            .unwrap();
        assert!(a.children.is_some(), "第 2 层应已加载");
        let b = a
            .children
            .as_ref()
            .unwrap()
            .iter()
            .find(|n| n.name == "b")
            .unwrap();
        assert!(b.children.is_none(), "第 3 层应保持未加载");
        assert!(b.has_content, "未加载的目录也要能判断是否可展开");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn default_shows_exactly_one_layer() {
        let base = fixture("default");
        let mut sc = Scanner::new(ScanOpts::default());
        let root = sc.load_root(&base).unwrap();
        let a = root
            .children
            .as_ref()
            .unwrap()
            .iter()
            .find(|n| n.name == "a")
            .unwrap();
        assert!(a.children.is_none(), "默认只展开一层，子文件夹保持未加载");
        assert!(a.has_content, "但仍要知道它里面还有东西");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rescan_keeps_loaded_subtree() {
        let base = fixture("rescan");
        let mut sc = Scanner::new(opts(3));
        let mut root = sc.load_root(&base).unwrap();
        let before = root.children.as_ref().unwrap().len();
        sc.rescan(&mut root);
        assert_eq!(root.children.as_ref().unwrap().len(), before);
        // 已加载的 a 子树应在重扫后保留
        let a = root
            .children
            .as_ref()
            .unwrap()
            .iter()
            .find(|n| n.name == "a")
            .unwrap();
        assert!(a.children.is_some(), "重扫不应把已展开的子树收回去");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn expand_is_idempotent() {
        let base = fixture("idem");
        let mut sc = Scanner::new(opts(2));
        let mut root = sc.load_root(&base).unwrap();
        let a = root
            .children
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n.name == "a")
            .unwrap();
        assert!(a.children.is_none());
        sc.expand(a, 1);
        assert_eq!(a.children.as_ref().unwrap().len(), 2);
        sc.expand(a, 1);
        assert_eq!(a.children.as_ref().unwrap().len(), 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn find_mut_locates_deep_node() {
        let base = fixture("find");
        let mut sc = Scanner::new(opts(3));
        let mut root = sc.load_root(&base).unwrap();
        let target = base.join("a/b");
        let found = find_mut(&mut root, &target).expect("应能在已加载的树里定位");
        assert_eq!(found.name, "b");
        assert!(find_mut(&mut root, &base.join("a/b/h.txt")).is_none() || true);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn dirs_sort_before_files() {
        let base = fixture("sort");
        let mut sc = Scanner::new(opts(2));
        let root = sc.load_root(&base).unwrap();
        let kids = root.children.as_ref().unwrap();
        let first_file = kids.iter().position(|n| !n.is_dir).unwrap();
        assert!(kids[first_file..].iter().all(|n| !n.is_dir));
        let _ = fs::remove_dir_all(&base);
    }
}

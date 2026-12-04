//! 节点备注：一份 JSON 存在用户目录，key 是文件的绝对路径。
//!
//! 备注不写进被浏览的目录，避免污染用户文件；也不跟随文件移动——
//! 这是刻意的：文件系统是唯一事实来源，备注属于"阅读层"。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Notes {
    file: PathBuf,
    map: HashMap<String, String>,
}

impl Notes {
    pub fn load() -> Self {
        let file = store_dir().join("notes.json");
        let map = std::fs::read_to_string(&file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { file, map }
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

    pub fn set(&mut self, p: &Path, text: String) {
        let key = p.to_string_lossy().into_owned();
        if text.trim().is_empty() {
            self.map.remove(&key);
        } else {
            self.map.insert(key, text);
        }
        self.persist();
    }

    fn persist(&self) {
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(&self.map) {
            let _ = std::fs::write(&self.file, s);
        }
    }
}

fn store_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".filemindmap")
}

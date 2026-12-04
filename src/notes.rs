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
        Self::from_file(store_dir().join("notes.json"))
    }

    pub fn from_file(file: PathBuf) -> Self {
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

    fn persist(&self) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let s = serde_json::to_string_pretty(&self.map)?;
        crate::file_io::atomic_write_text(&self.file, &s, None)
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
}

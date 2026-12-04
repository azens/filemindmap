//! 文件预览：图片直接解码，文本读前 64KB，其余交给 macOS 的 Quick Look
//! （`qlmanage -t`）生成缩略图——这样 PDF、Office、视频封面都能覆盖，
//! 不必自己集成一堆解析器。

use eframe::egui;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

pub enum Data {
    Image(egui::ColorImage),
    Text(String),
    Info(String),
}

/// 在后台线程加载，完成后 `request_repaint` 唤醒 UI。
pub fn spawn(path: PathBuf, ctx: egui::Context) -> Receiver<Result<Data, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(load(&path));
        ctx.request_repaint();
    });
    rx
}

/// 走内置解码的图片
const IMAGE_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "heic", "tif", "tiff",
];

/// 走内置文本预览的白名单
const TEXT_EXT: &[&str] = &[
    "md",
    "markdown",
    "mdown",
    "txt",
    "text",
    "log",
    "rst",
    "org",
    "csv",
    "tsv",
    "rs",
    "toml",
    "json",
    "jsonc",
    "yaml",
    "yml",
    "ini",
    "conf",
    "cfg",
    "env",
    "properties",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "py",
    "go",
    "java",
    "kt",
    "swift",
    "rb",
    "php",
    "lua",
    "pl",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "cs",
    "m",
    "mm",
    "css",
    "scss",
    "less",
    "html",
    "htm",
    "xml",
    "svg",
    "sh",
    "bash",
    "zsh",
    "fish",
    "sql",
    "gradle",
    "makefile",
    "dockerfile",
    "gitignore",
    "lock",
];

/// 交给 macOS Quick Look 出缩略图（PDF、Office、iWork、音视频、电子书…）
const QUICKLOOK_EXT: &[&str] = &[
    "pdf", "epub", "mobi", "pages", "numbers", "key", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
    "rtf", "odt", "ods", "odp", "sketch", "fig", "psd", "ai", "eps", "mp4", "mov", "m4v", "avi",
    "mkv", "mp3", "m4a", "wav", "aiff", "flac", "aac", "3gp", "webm", "raw", "cr2", "nef", "arw",
    "dng",
];

/// 明确是二进制、预览没有意义的：直接出信息卡，不浪费时间跑 Quick Look
const BINARY_EXT: &[&str] = &[
    "dmg",
    "pkg",
    "mpkg",
    "iso",
    "img",
    "bin",
    "dat",
    "o",
    "a",
    "so",
    "dylib",
    "dll",
    "exe",
    "msi",
    "class",
    "jar",
    "war",
    "woff",
    "woff2",
    "ttf",
    "otf",
    "eot",
    "db",
    "sqlite",
    "sqlite3",
    "mdb",
    "zip",
    "gz",
    "tgz",
    "bz2",
    "xz",
    "7z",
    "rar",
    "tar",
    "pt",
    "pth",
    "onnx",
    "ckpt",
    "safetensors",
    "gguf",
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Route {
    Image,
    Text,
    QuickLook,
    Blocked,
}

/// 先看扩展名，扩展名不足以判断时再看文件头。
fn route(path: &Path, head: Option<&[u8]>) -> Route {
    let ext = ext_of(path);
    if IMAGE_EXT.contains(&ext.as_str()) {
        return Route::Image;
    }
    if TEXT_EXT.contains(&ext.as_str()) {
        return Route::Text;
    }
    // Quick Look 白名单优先于文件头嗅探：PDF 内部就有 NUL 字节，
    // 不先认领会被当成二进制挡掉。
    if QUICKLOOK_EXT.contains(&ext.as_str()) {
        return Route::QuickLook;
    }
    if BINARY_EXT.contains(&ext.as_str()) {
        return Route::Blocked;
    }
    // 未知扩展名（或没扩展名）：嗅一下文件头，含 NUL 就当二进制
    match head {
        Some(bytes) if !bytes.is_empty() && !bytes.contains(&0) => {
            // 截到 200 字节再试一次：多字节字符可能正好被 4096 切断
            if std::str::from_utf8(bytes).is_ok()
                || std::str::from_utf8(&bytes[..bytes.len().min(200)]).is_ok()
            {
                Route::Text
            } else {
                Route::QuickLook
            }
        }
        Some(_) => Route::Blocked,
        None => Route::QuickLook,
    }
}

fn head_of(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 4096];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn load(path: &Path) -> Result<Data, String> {
    let md = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if md.is_dir() {
        return Ok(Data::Info(dir_summary(path)));
    }

    let head = head_of(path);
    let route = route(path, head.as_deref());

    if route == Route::Blocked {
        return Ok(Data::Info(binary_note(path, md.len())));
    }

    if route == Route::Image && md.len() <= 64 * 1024 * 1024 {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        return decode(&bytes);
    }

    if route == Route::Text && md.len() <= 8 * 1024 * 1024 {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        file.take(64 * 1024)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        if let Ok(text) = String::from_utf8(buf) {
            let lines: Vec<&str> = text.lines().take(500).collect();
            let mut body = lines.join("\n");
            let total = text.lines().count();
            if total >= 500 {
                body.push_str("\n\n… 仅显示前 500 行");
            }
            return Ok(Data::Text(body));
        }
    }

    #[cfg(target_os = "macos")]
    if route == Route::QuickLook
        && let Ok(data) = quicklook(path)
    {
        return Ok(data);
    }

    Ok(Data::Info(describe(path, md.len())))
}

fn decode(bytes: &[u8]) -> Result<Data, String> {
    let mut img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    if img.width() > 2400 || img.height() > 2400 {
        img = img.thumbnail(2400, 2400);
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(Data::Image(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        rgba.as_raw(),
    )))
}

#[cfg(target_os = "macos")]
fn quicklook(path: &Path) -> Result<Data, String> {
    let out = std::env::temp_dir().join(format!("fmm-ql-{}", std::process::id()));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    let output = Command::new("qlmanage")
        .args(["-t", "-s", "2400", "-o"])
        .arg(&out)
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;

    let name = path
        .file_name()
        .ok_or_else(|| String::from("无文件名"))?
        .to_string_lossy()
        .into_owned();
    let png = out.join(format!("{name}.png"));

    let result = std::fs::read(&png)
        .map_err(|_| format!("Quick Look 未生成预览（exit={:?}）", output.status.code()));
    let _ = std::fs::remove_file(&png);
    decode(&result?)
}

fn binary_note(path: &Path, size: u64) -> String {
    format!(
        "{}\n\n{}\n{}\n\n二进制文件，不做内容预览。\n双击可用系统程序打开。",
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        crate::tree::human_size(size),
        path.display()
    )
}

fn describe(path: &Path, size: u64) -> String {
    format!(
        "{}\n\n{}\n{}\n\n此类型没有可用预览。",
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        crate::tree::human_size(size),
        path.display()
    )
}

fn dir_summary(path: &Path) -> String {
    let mut dirs = 0;
    let mut files = 0;
    let mut bytes = 0u64;
    if let Ok(read) = std::fs::read_dir(path) {
        for e in read.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                dirs += 1;
            } else {
                files += 1;
                bytes += md.len();
            }
        }
    }
    format!(
        "{}\n\n目录 · {dirs} 个子文件夹 · {files} 个文件\n直接内容合计 {}",
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        crate::tree::human_size(bytes)
    )
}

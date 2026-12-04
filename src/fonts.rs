use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

#[derive(Default)]
struct FontSet {
    latin: Vec<PathBuf>,
    cjk: Vec<PathBuf>,
    mono: Vec<PathBuf>,
}

fn system_fonts() -> FontSet {
    #[cfg(target_os = "macos")]
    {
        // PingFang's AssetsV2 directory includes a hash that changes with system updates.
        let mut cjk = Vec::new();
        if let Ok(dir) = std::fs::read_dir("/System/Library/AssetsV2") {
            for entry in dir.flatten() {
                if !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("com_apple_MobileAsset_Font")
                {
                    continue;
                }
                cjk.push(entry.path().join("AssetData/PingFang.ttc"));
                if let Ok(subs) = std::fs::read_dir(entry.path()) {
                    for sub in subs.flatten() {
                        cjk.push(sub.path().join("AssetData/PingFang.ttc"));
                    }
                }
            }
        }
        cjk.extend([
            PathBuf::from("/System/Library/Fonts/Hiragino Sans GB.ttc"),
            PathBuf::from("/System/Library/Fonts/STHeiti Light.ttc"),
            PathBuf::from("/System/Library/Fonts/Supplemental/Arial Unicode.ttf"),
        ]);
        FontSet {
            latin: vec![PathBuf::from("/System/Library/Fonts/SFNS.ttf")],
            cjk,
            mono: vec![PathBuf::from("/System/Library/Fonts/SFNSMono.ttf")],
        }
    }
    #[cfg(target_os = "windows")]
    {
        let dir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("Fonts");
        FontSet {
            latin: vec![dir.join("segoeui.ttf")],
            cjk: vec![
                dir.join("msyh.ttc"),
                dir.join("msyh.ttf"),
                dir.join("simhei.ttf"),
                dir.join("simsun.ttc"),
            ],
            mono: vec![dir.join("consola.ttf"), dir.join("cour.ttf")],
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut set = FontSet {
            latin: vec![
                PathBuf::from("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"),
                PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
            ],
            cjk: vec![
                PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
                PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
                PathBuf::from("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc"),
                PathBuf::from("/usr/share/fonts/truetype/arphic/uming.ttc"),
            ],
            mono: vec![
                PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
                PathBuf::from("/usr/share/fonts/opentype/noto/NotoSansMono-Regular.ttf"),
            ],
        };
        #[cfg(target_os = "linux")]
        for (family, paths) in [
            ("sans-serif:lang=en", &mut set.latin),
            ("sans-serif:lang=zh-cn", &mut set.cjk),
            ("monospace:lang=en", &mut set.mono),
        ] {
            if let Some(path) = fontconfig_match(family) {
                paths.insert(0, path);
            }
        }
        set
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        FontSet::default()
    }
}

#[cfg(target_os = "linux")]
fn fontconfig_match(family: &str) -> Option<PathBuf> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", family])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = std::str::from_utf8(&output.stdout).ok()?.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn first_readable(paths: &[PathBuf]) -> Option<Vec<u8>> {
    paths.iter().find_map(|path| std::fs::read(path).ok())
}

/// Uses installed system fonts when available, retaining egui's built-in fallbacks.
/// CJK glyphs still require a suitable system font; a missing font cannot be synthesized.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let set = system_fonts();

    for (name, paths, family) in [
        ("ui-latin", &set.latin, egui::FontFamily::Proportional),
        ("ui-mono", &set.mono, egui::FontFamily::Monospace),
    ] {
        if let Some(bytes) = first_readable(paths) {
            fonts
                .font_data
                .insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.to_owned());
        }
    }

    if let Some(bytes) = first_readable(&set.cjk) {
        fonts.font_data.insert(
            "ui-cjk".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        // Keep Latin system/built-in mono fonts first to preserve code alignment.
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .push("ui-cjk".to_owned());
        }
    }
    // Google Noto Emoji, SIL OFL: google/fonts@b979dba422e445492b0eb9951ac52ee0b4d648c3.
    // egui's optional built-in emoji subset omits common characters such as U+1F642.
    fonts.font_data.insert(
        "emoji".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/NotoEmoji.ttf"
        ))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("emoji".to_owned());
    }
    ctx.set_fonts(fonts);

    // Sizes are logical egui points; the platform's DPI scale is handled by eframe.
    ctx.all_styles_mut(|style| {
        for (text_style, size, family) in [
            (egui::TextStyle::Small, 11.0, egui::FontFamily::Proportional),
            (egui::TextStyle::Body, 13.0, egui::FontFamily::Proportional),
            (
                egui::TextStyle::Button,
                13.0,
                egui::FontFamily::Proportional,
            ),
            (
                egui::TextStyle::Heading,
                17.0,
                egui::FontFamily::Proportional,
            ),
            (
                egui::TextStyle::Monospace,
                13.0,
                egui::FontFamily::Monospace,
            ),
        ] {
            style
                .text_styles
                .insert(text_style, egui::FontId::new(size, family));
        }
    });
}

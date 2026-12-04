//! 布局：右向展开的思维导图。父节点纵向居中于其子项组，
//! 展开的文件夹用一个圆角容器把直接子项圈起来。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use eframe::egui;
use eframe::egui::{Rect, pos2, vec2};

use crate::tree::{Kind, Node, human_size, rel_short};

pub const NODE_H: f32 = 22.0;
pub const COL_GAP: f32 = 34.0;
/// 卡片宽度按内容伸缩，只做上下限约束
pub const CARD_MIN_W: f32 = 98.0;
pub const CARD_MAX_W: f32 = 320.0;
// 内边距（刻意压小，把空间留给文字）
pub const PAD_L: f32 = 7.0;
pub const PAD_R: f32 = 7.0;
pub const ICON_W: f32 = 11.0;
pub const ICON_GAP: f32 = 5.0;
/// 名称与右侧角标/元信息之间的最小呼吸
const MID_GAP: f32 = 12.0;
pub const ROW_GAP: f32 = 4.0;
pub const GROUP_PAD: f32 = 5.0;
pub const FONT_SIZE: f32 = 12.5;
pub const META_SIZE: f32 = 10.0;
/// 卡片圆角（世界坐标）
pub const CORNER: f32 = 4.0;
/// 分组框圆角
pub const GROUP_CORNER: f32 = 10.0;
/// 角标胶囊高度
pub const BADGE_H: f32 = 12.5;
pub const BADGE_SIZE: f32 = 10.0;

/// 一级分支的颜色：按黄金角推进色相，相邻分支色差明显且不重复。
///
/// 原来是从 8 色调色板里取模，一个目录有 40 多个子项时会循环五遍，
/// 相同颜色挨在一起反而看不出分组，整屏也像打翻的调色盘。
pub fn branch_color(branch: usize) -> egui::Color32 {
    let hue = (branch as f32 * 137.508) % 360.0;
    hsl(hue, 0.58, 0.60)
}

fn hsl(h: f32, s: f32, l: f32) -> egui::Color32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r, g, b) = match (h as u32) / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    egui::Color32::from_rgb(
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

pub struct Placed {
    pub label: String,
    /// 文件：大小 · 时间；目录留空（用角标表达）
    pub meta: String,
    /// 右侧角标：目录的子项数（折叠时带 ‹ 前缀）
    pub badge: Option<String>,
    pub kind: Kind,
    pub path: PathBuf,
    pub rect: Rect,
    pub depth: usize,
    pub branch: usize,
    pub is_dir: bool,
    pub expanded: bool,
    pub omitted: usize,
    pub parent: Option<usize>,
    /// 子项容器（仅展开的文件夹）
    pub group: Option<Rect>,
}

pub struct Graph {
    pub nodes: Vec<Placed>,
    pub bounds: Rect,
}

impl Default for Graph {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            bounds: Rect::NOTHING,
        }
    }
}

/// 按字符类别估算宽度（窄字母/宽字母/大写/数字/CJK 分开算），
/// 比一律 0.55em 准得多，卡片宽度才不会虚胖。
fn ch_em(c: char) -> f32 {
    match c {
        ' ' => 0.28,
        'i' | 'l' | 'j' | 't' | 'f' | 'I' | 'r' | '.' | ',' | ':' | ';' | '|' | '!' | '\''
        | '(' | ')' | '[' | ']' => 0.32,
        'm' | 'w' | 'M' | 'W' => 0.86,
        c if c.is_ascii_uppercase() => 0.66,
        c if c.is_ascii_digit() => 0.57,
        c if (c as u32) > 0x2E80 => 1.0,
        _ => 0.53,
    }
}

fn text_w(s: &str, size: f32) -> f32 {
    s.chars().map(ch_em).sum::<f32>() * size
}

fn clip(s: &str, max_w: f32, size: f32) -> String {
    if text_w(s, size) <= max_w {
        return s.to_owned();
    }
    let mut w = 0.0f32;
    let mut out = String::new();
    for ch in s.chars() {
        let cw = ch_em(ch) * size;
        if w + cw > max_w - size {
            out.push('…');
            break;
        }
        w += cw;
        out.push(ch);
    }
    out
}

/// 卡片内容：名称、右侧元信息、角标。宽度完全由这三者决定。
struct Content {
    label: String,
    meta: String,
    badge: Option<String>,
}

fn content_of(n: &Node, expanded: bool, kids: usize) -> Content {
    if n.is_dir {
        let badge = if expanded {
            (kids > 0).then(|| kids.to_string())
        } else if kids > 0 {
            Some(format!("‹{kids}"))
        } else if n.has_content {
            Some(String::from("›"))
        } else {
            None
        };
        // 名称可用的最大空间
        let right = badge
            .as_deref()
            .filter(|b| *b != "›")
            .map(|b| text_w(b, BADGE_SIZE) + 10.0 + MID_GAP)
            .unwrap_or(MID_GAP);
        let avail = CARD_MAX_W - PAD_L - ICON_W - ICON_GAP - right - PAD_R;
        Content {
            label: clip(&n.name, avail, FONT_SIZE),
            meta: String::new(),
            badge,
        }
    } else {
        let t = rel_short(n.modified);
        let meta = if t.is_empty() {
            human_size(n.size)
        } else {
            format!("{} · {t}", human_size(n.size))
        };
        let right = text_w(&meta, META_SIZE) + MID_GAP;
        let avail = CARD_MAX_W - PAD_L - ICON_W - ICON_GAP - right - PAD_R;
        Content {
            label: clip(&n.name, avail, FONT_SIZE),
            meta,
            badge: None,
        }
    }
}

fn card_width(c: &Content) -> f32 {
    let right = match &c.badge {
        Some(b) if b == "›" => 14.0 + MID_GAP,
        Some(b) => (text_w(b, BADGE_SIZE) + 10.0).max(20.0) + 6.0 + MID_GAP,
        None => text_w(&c.meta, META_SIZE) + MID_GAP,
    };
    let w = PAD_L + ICON_W + ICON_GAP + text_w(&c.label, FONT_SIZE) + right + PAD_R;
    w.clamp(CARD_MIN_W, CARD_MAX_W)
}

fn is_expanded(n: &Node, collapsed: &HashSet<PathBuf>) -> bool {
    n.is_dir && n.children.is_some() && !collapsed.contains(&n.path)
}

fn height_of(n: &Node, collapsed: &HashSet<PathBuf>, memo: &mut HashMap<usize, f32>) -> f32 {
    if let Some(v) = memo.get(&n.id) {
        return *v;
    }
    let h = match (&n.children, is_expanded(n, collapsed)) {
        (Some(kids), true) if !kids.is_empty() => {
            let mut total = 0.0;
            for (i, c) in kids.iter().enumerate() {
                if i > 0 {
                    total += ROW_GAP;
                }
                total += height_of(c, collapsed, memo);
            }
            // 为分组框预留上下留白，避免相邻分组框互相压住
            (total + GROUP_PAD * 2.0).max(NODE_H)
        }
        _ => NODE_H,
    };
    memo.insert(n.id, h);
    h
}

/// 每列的最大卡片宽度：同一层的卡片左对齐、宽度各自内容决定，但列间距按最宽的那张算。
fn collect_cols(n: &Node, depth: usize, collapsed: &HashSet<PathBuf>, cols: &mut Vec<f32>) {
    let expanded = is_expanded(n, collapsed);
    let kids = n.children.as_ref().map(|k| k.len()).unwrap_or(0);
    let w = card_width(&content_of(n, expanded, kids));
    if cols.len() <= depth {
        cols.resize(depth + 1, 0.0);
    }
    cols[depth] = cols[depth].max(w);
    if expanded && let Some(k) = n.children.as_ref() {
        for c in k {
            collect_cols(c, depth + 1, collapsed, cols);
        }
    }
}

fn col_x(cols: &[f32], depth: usize) -> f32 {
    let mut x = 0.0;
    for d in 0..depth {
        x += cols.get(d).copied().unwrap_or(CARD_MIN_W) + COL_GAP;
    }
    x
}

pub fn build(root: &Node, collapsed: &HashSet<PathBuf>) -> Graph {
    let mut cols: Vec<f32> = Vec::new();
    collect_cols(root, 0, collapsed, &mut cols);

    let mut memo = HashMap::new();
    let mut nodes = Vec::new();
    place(
        root, 0, 0, 0.0, None, collapsed, &cols, &mut memo, &mut nodes,
    );

    let mut bounds = Rect::NOTHING;
    for p in &nodes {
        bounds = bounds.union(p.rect);
        if let Some(g) = p.group {
            bounds = bounds.union(g);
        }
    }
    if bounds == Rect::NOTHING {
        bounds = Rect::from_min_size(pos2(0.0, 0.0), vec2(CARD_MIN_W, NODE_H));
    }
    Graph { nodes, bounds }
}

#[allow(clippy::too_many_arguments)]
fn place(
    n: &Node,
    depth: usize,
    branch: usize,
    y_top: f32,
    parent: Option<usize>,
    collapsed: &HashSet<PathBuf>,
    cols: &[f32],
    memo: &mut HashMap<usize, f32>,
    out: &mut Vec<Placed>,
) -> usize {
    let block_h = height_of(n, collapsed, memo);
    let y = y_top + (block_h - NODE_H) * 0.5;
    let x = col_x(cols, depth);

    let expanded = is_expanded(n, collapsed);
    let kids = n.children.as_ref().map(|k| k.len()).unwrap_or(0);
    let kind = Kind::of(&n.name, n.is_dir);
    let content = content_of(n, expanded, kids);
    let w = card_width(&content);
    let rect = Rect::from_min_size(pos2(x, y), vec2(w, NODE_H));

    let idx = out.len();
    out.push(Placed {
        label: content.label,
        meta: content.meta,
        badge: content.badge,
        kind,
        path: n.path.clone(),
        rect,
        depth,
        branch,
        is_dir: n.is_dir,
        expanded,
        omitted: n.omitted,
        parent,
        group: None,
    });

    if expanded && let Some(k) = n.children.as_ref().filter(|k| !k.is_empty()) {
        let mut kids_total = 0.0;
        for (i, c) in k.iter().enumerate() {
            if i > 0 {
                kids_total += ROW_GAP;
            }
            kids_total += height_of(c, collapsed, memo);
        }
        let mut cy = y_top + (block_h - kids_total) * 0.5;
        let mut union = Rect::NOTHING;
        for (i, c) in k.iter().enumerate() {
            let child_branch = if depth == 0 { i } else { branch };
            let ci = place(
                c,
                depth + 1,
                child_branch,
                cy,
                Some(idx),
                collapsed,
                cols,
                memo,
                out,
            );
            union = union.union(out[ci].rect);
            cy += height_of(c, collapsed, memo) + ROW_GAP;
        }
        // 根节点不画容器：否则一级子项全被框在一起，连线也被迫绕到框中心
        if depth > 0 {
            out[idx].group = Some(union.expand(GROUP_PAD));
        }
    }

    idx
}

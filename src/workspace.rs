//! 工作区布局由 egui 管理，所有编辑器都是可停靠的原生面板。
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use eframe::egui;
use egui_tiles::{
    Behavior, Container, SimplificationOptions, Tile, TileId, Tiles, Tree, UiResponse,
};

use crate::editor::{DocumentKind, EditorId};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub enum Pane {
    Map,
    Preview,
    Editor {
        id: EditorId,
        path: PathBuf,
        kind: DocumentKind,
    },
}

#[derive(Clone, serde::Serialize)]
pub struct WorkspaceState {
    tree: Tree<Pane>,
}

impl<'de> serde::Deserialize<'de> for WorkspaceState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Read the serialized tree's private sizing/allocator metadata as well as
        // its public topology, before allowing egui_tiles to recurse through it.
        #[derive(serde::Deserialize)]
        struct State {
            tree: SavedTree,
        }
        #[derive(serde::Deserialize)]
        struct SavedTree {
            id: egui::Id,
            root: Option<TileId>,
            tiles: SavedTiles,
            width: Option<f32>,
            height: Option<f32>,
        }
        #[derive(serde::Deserialize)]
        struct SavedTiles {
            #[serde(rename = "next_tile_id")]
            _next_tile_id: u64,
            tiles: HashMap<TileId, Tile<Pane>>,
            invisible: HashSet<TileId>,
        }
        let saved = State::deserialize(deserializer)?.tree;
        let invalid = |message| <D::Error as serde::de::Error>::custom(message);
        if [saved.width, saved.height]
            .into_iter()
            .flatten()
            .any(|n| !n.is_finite() || n < 0.0)
        {
            return Err(invalid("invalid workspace dimensions"));
        }
        let root = saved
            .root
            .ok_or_else(|| invalid("missing workspace root"))?;
        if saved
            .tiles
            .invisible
            .iter()
            .any(|id| !saved.tiles.tiles.contains_key(id))
        {
            return Err(invalid("invalid workspace tile metadata"));
        }
        let mut visited = HashSet::new();
        let mut pending = vec![(root, 0)];
        let mut maps = 0;
        let mut previews = 0;
        let mut editors = HashSet::new();
        let mut documents = HashSet::new();
        while let Some((id, depth)) = pending.pop() {
            if depth > 128 || !visited.insert(id) {
                return Err(invalid(
                    "workspace cycle, shared child, or excessive nesting",
                ));
            }
            let tile = saved
                .tiles
                .tiles
                .get(&id)
                .ok_or_else(|| invalid("missing workspace tile"))?;
            match tile {
                Tile::Pane(Pane::Map) => maps += 1,
                Tile::Pane(Pane::Preview) => previews += 1,
                Tile::Pane(Pane::Editor { id, path, kind }) => {
                    if !editors.insert(*id)
                        || !documents.insert((path, matches!(kind, DocumentKind::Note)))
                    {
                        return Err(invalid("duplicate document or editor identity"));
                    }
                }
                Tile::Container(container) => {
                    match container {
                        Container::Tabs(tabs) => {
                            if tabs
                                .active
                                .is_some_and(|active| !tabs.children.contains(&active))
                            {
                                return Err(invalid("active workspace tab is not a child"));
                            }
                        }
                        Container::Linear(linear) => {
                            if linear
                                .shares
                                .iter()
                                .any(|(_, share)| !share.is_finite() || *share < 0.0)
                                || !linear
                                    .children
                                    .iter()
                                    .map(|id| linear.shares[*id])
                                    .sum::<f32>()
                                    .is_finite()
                            {
                                return Err(invalid("invalid workspace split shares"));
                            }
                        }
                        Container::Grid(grid) => {
                            if matches!(grid.layout, egui_tiles::GridLayout::Columns(n) if n == 0 || n > saved.tiles.tiles.len())
                                || [&grid.col_shares, &grid.row_shares]
                                    .into_iter()
                                    .any(|shares| {
                                        shares
                                            .iter()
                                            .any(|share| !share.is_finite() || *share < 0.0)
                                            || !shares.iter().sum::<f32>().is_finite()
                                    })
                            {
                                return Err(invalid("invalid workspace grid sizing"));
                            }
                        }
                    }
                    pending.extend(container.children().map(|child| (*child, depth + 1)));
                }
            }
        }
        if visited.len() != saved.tiles.tiles.len() || maps != 1 || previews > 1 {
            return Err(invalid(
                "workspace must contain one connected map and at most one preview",
            ));
        }
        let mut tiles = Tiles::default();
        for (id, tile) in saved.tiles.tiles {
            tiles.insert(id, tile);
        }
        for id in saved.tiles.invisible {
            tiles.set_visible(id, false);
        }
        // Persisted allocation counters are ignored; restore compacts identities
        // before either allocator can be used.
        let mut tree = Tree::new(saved.id, root, tiles);
        tree.set_width(saved.width.unwrap_or(f32::INFINITY));
        tree.set_height(saved.height.unwrap_or(f32::INFINITY));
        Ok(Self { tree })
    }
}

#[derive(Clone, Copy)]
pub enum MainPane {
    Map,
    Preview,
}

pub struct Workspace {
    tree: Tree<Pane>,
    next_editor: EditorId,
    titles: HashMap<EditorId, String>,
    changed: bool,
}

#[derive(Default)]
pub struct WorkspaceFrame {
    pub close: Vec<EditorId>,
    pub changed: bool,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut tiles = Tiles::default();
        let map = tiles.insert_pane(Pane::Map);
        let root = tiles.insert_tab_tile(vec![map]);
        Self {
            tree: Tree::new(egui::Id::unique("workspace"), root, tiles),
            next_editor: 1,
            titles: HashMap::new(),
            changed: false,
        }
    }
}

impl Workspace {
    pub fn snapshot(&self) -> WorkspaceState {
        WorkspaceState {
            tree: self.tree.clone(),
        }
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = (&Path, DocumentKind)> {
        self.tree.tiles.iter().filter_map(|(_, tile)| match tile {
            Tile::Pane(Pane::Editor { path, kind, .. }) => Some((path.as_path(), *kind)),
            _ => None,
        })
    }

    /// Update pane paths in place, retaining every tile, tab, split, and EditorId.
    pub(crate) fn rebase_paths(&mut self, old: &Path, new: &Path) {
        let mut changed = false;
        for (_, tile) in self.tree.tiles.iter_mut() {
            if let Tile::Pane(Pane::Editor { path, .. }) = tile
                && let Some(destination) = crate::relocation::rebased_path(path, old, new)
            {
                *path = destination;
                changed = true;
            }
        }
        if changed {
            self.refresh_titles();
            self.changed = true;
        }
    }

    pub fn restore(state: WorkspaceState) -> Self {
        let mut tree = state.tree;
        let mut old_ids: Vec<_> = tree.tiles.tile_ids().collect();
        old_ids.sort_unstable_by_key(|id| id.0);
        let remapped: HashMap<_, _> = old_ids
            .iter()
            .enumerate()
            .map(|(index, &old)| (old, TileId::from_u64(index as u64)))
            .collect();
        let mut tiles = Tiles::default();
        let mut next_editor = 1;
        for old in old_ids {
            let id = remapped[&old];
            let visible = tree.tiles.is_visible(old);
            let mut tile = tree.tiles.remove(old).expect("retained workspace tile");
            match &mut tile {
                Tile::Pane(Pane::Editor { id, .. }) => {
                    *id = next_editor;
                    next_editor += 1;
                }
                Tile::Container(Container::Tabs(tabs)) => {
                    for child in &mut tabs.children {
                        *child = remapped[child];
                    }
                    tabs.active = tabs.active.map(|active| remapped[&active]);
                }
                Tile::Container(Container::Linear(linear)) => {
                    for child in &mut linear.children {
                        *child = remapped[child];
                    }
                    let shares = std::mem::take(&mut linear.shares);
                    for (child, &share) in &shares {
                        if let Some(&child) = remapped.get(child) {
                            linear.shares.set_share(child, share);
                        }
                    }
                }
                Tile::Container(container) => {
                    // Grid exposes replacement, not mutable cells. Zero-based
                    // compact IDs never exceed their sorted old IDs, so replacing
                    // in ascending order cannot overwrite an unremapped child.
                    // The library keeps every grid hole and sizing share intact.
                    let mut children: Vec<_> = container.children().copied().collect();
                    children.sort_unstable_by_key(|child| child.0);
                    for child in children {
                        let _ = container.replace_child(child, remapped[&child]);
                    }
                }
                _ => {}
            }
            tiles.insert(id, tile);
            tiles.set_visible(id, visible);
        }
        tiles.recompute_next_tile_id();
        tree.root = tree.root.map(|root| remapped[&root]);
        tree.tiles = tiles;
        let mut workspace = Self {
            tree,
            next_editor,
            titles: HashMap::new(),
            changed: false,
        };
        workspace.refresh_titles();
        // Preview content is transient and is never part of WorkspaceState.
        workspace.set_preview_visible(false);
        workspace
    }

    pub fn open(&mut self, path: PathBuf, kind: DocumentKind) {
        let existing = self.tree.tiles.iter().find_map(|(id, tile)| {
            matches!(tile, Tile::Pane(Pane::Editor { path: p, kind: k, .. }) if p == &path && *k == kind).then_some(*id)
        });
        if let Some(id) = existing {
            self.activate_tile(id);
            return;
        }
        let sibling =
            self.tree.tiles.iter().find_map(|(id, tile)| {
                matches!(tile, Tile::Pane(Pane::Editor { .. })).then_some(*id)
            });
        let parent = sibling.and_then(|id| self.tree.tiles.parent_of(id));
        let id = self.next_editor;
        self.next_editor += 1;
        let note = self.tree.tiles.insert_pane(Pane::Editor { id, path, kind });
        if let Some(parent) = parent
            && let Some(Tile::Container(Container::Tabs(tabs))) = self.tree.tiles.get_mut(parent)
        {
            tabs.add_child(note);
            tabs.active = Some(note);
        } else {
            let tabs = self.tree.tiles.insert_tab_tile(vec![note]);
            self.tree.root = Some(match self.tree.root {
                Some(root) => self.tree.tiles.insert_horizontal_tile(vec![root, tabs]),
                None => tabs,
            });
        }
        self.activate_tile(note);
        self.changed = true;
        self.refresh_titles();
    }

    pub fn close_editor(&mut self, editor: EditorId) {
        let tile = self.tree.tiles.iter().find_map(|(id, tile)| {
            matches!(tile, Tile::Pane(Pane::Editor { id: note, .. }) if *note == editor)
                .then_some(*id)
        });
        if let Some(tile) = tile {
            self.tree.remove_recursively(tile);
            self.refresh_titles();
            self.changed = true;
        }
    }

    pub fn activate_editor(&mut self, editor: EditorId) {
        let tile = self.tree.tiles.iter().find_map(|(tile, pane)| {
            matches!(pane, Tile::Pane(Pane::Editor { id, .. }) if *id == editor).then_some(*tile)
        });
        if let Some(tile) = tile {
            self.activate_tile(tile);
        }
    }

    pub fn set_preview_visible(&mut self, visible: bool) {
        let preview = self
            .tree
            .tiles
            .iter()
            .find_map(|(id, tile)| matches!(tile, Tile::Pane(Pane::Preview)).then_some(*id));
        if visible == preview.is_some() {
            return;
        }
        if let Some(preview) = preview {
            self.tree.remove_recursively(preview);
            // Remove empty preview hosts and collapse their single-child splits,
            // without merging unrelated tab groups or changing split shares.
            self.tree.simplify(&SimplificationOptions {
                prune_empty_tabs: true,
                prune_empty_containers: true,
                prune_single_child_containers: true,
                all_panes_must_have_tabs: true,
                ..SimplificationOptions::OFF
            });
        } else {
            let map = self
                .tree
                .tiles
                .iter()
                .find_map(|(id, tile)| matches!(tile, Tile::Pane(Pane::Map)).then_some(*id))
                .expect("workspace contains its map");
            let map_parent = self.tree.tiles.parent_of(map);
            let map_group = map_parent
                .filter(|parent| {
                    matches!(
                        self.tree.tiles.get(*parent),
                        Some(Tile::Container(Container::Tabs(_)))
                    )
                })
                .unwrap_or(map);
            let parent = self.tree.tiles.parent_of(map_group);
            let left = if map_group == map {
                self.tree.tiles.insert_tab_tile(vec![map])
            } else {
                map_group
            };
            let preview = self.tree.tiles.insert_pane(Pane::Preview);
            let right = self.tree.tiles.insert_tab_tile(vec![preview]);
            let split = self.tree.tiles.insert_container(Container::Linear(
                egui_tiles::Linear::new_binary(
                    egui_tiles::LinearDir::Horizontal,
                    [left, right],
                    2.0 / 3.0,
                ),
            ));
            if let Some(parent) = parent {
                let Some(Tile::Container(container)) = self.tree.tiles.get_mut(parent) else {
                    unreachable!("workspace pane parent is a container");
                };
                let _ = container.replace_child(map_group, split);
            } else {
                self.tree.root = Some(split);
            }
        }
        self.changed = true;
    }

    pub fn activate_main_pane(&mut self, pane: MainPane) {
        if matches!(pane, MainPane::Preview) {
            self.set_preview_visible(true);
        }
        let tile = self.tree.tiles.iter().find_map(|(id, tile)| {
            matches!(
                (pane, tile),
                (MainPane::Map, Tile::Pane(Pane::Map))
                    | (MainPane::Preview, Tile::Pane(Pane::Preview))
            )
            .then_some(*id)
        });
        if let Some(tile) = tile {
            self.activate_tile(tile);
        }
    }

    fn activate_tile(&mut self, mut child: TileId) {
        while let Some(parent) = self.tree.tiles.parent_of(child) {
            if let Some(Tile::Container(Container::Tabs(tabs))) = self.tree.tiles.get_mut(parent)
                && tabs.active != Some(child)
            {
                tabs.active = Some(child);
                self.changed = true;
            }
            child = parent;
        }
    }

    fn refresh_titles(&mut self) {
        let documents: Vec<_> = self
            .tree
            .tiles
            .iter()
            .filter_map(|(_, tile)| match tile {
                Tile::Pane(Pane::Editor { id, path, kind }) => Some((*id, path, *kind)),
                _ => None,
            })
            .collect();
        self.titles.clear();
        for &(id, path, kind) in &documents {
            let mut suffix = path.as_path();
            let mut ancestor = path.parent();
            while let Some(parent) = ancestor {
                let candidate = path.strip_prefix(parent).expect("parent is an ancestor");
                if !documents
                    .iter()
                    .any(|&(_, other, _)| other != path && other.ends_with(candidate))
                {
                    suffix = candidate;
                    break;
                }
                ancestor = parent.parent();
            }
            let name = suffix
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            self.titles.insert(
                id,
                match kind {
                    DocumentKind::Note => format!("备注 · {name}"),
                    DocumentKind::File => name,
                },
            );
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        render: impl FnMut(&mut egui::Ui, &mut Pane),
    ) -> WorkspaceFrame {
        let mut behavior = WorkspaceBehavior {
            render,
            output: WorkspaceFrame {
                changed: std::mem::take(&mut self.changed),
                ..Default::default()
            },
            titles: &self.titles,
        };
        self.tree.ui(&mut behavior, ui);
        behavior.output
    }
}

struct WorkspaceBehavior<'a, F> {
    render: F,
    output: WorkspaceFrame,
    titles: &'a HashMap<EditorId, String>,
}

impl<F: FnMut(&mut egui::Ui, &mut Pane)> Behavior<Pane> for WorkspaceBehavior<'_, F> {
    fn pane_ui(&mut self, ui: &mut egui::Ui, _: TileId, pane: &mut Pane) -> UiResponse {
        (self.render)(ui, pane);
        UiResponse::None
    }

    fn tab_title_for_pane(&mut self, pane: &Pane) -> egui::WidgetText {
        match pane {
            Pane::Map => "思维导图".into(),
            Pane::Preview => "预览".into(),
            Pane::Editor { id, .. } => self
                .titles
                .get(id)
                .expect("document titles refreshed on open and close")
                .clone()
                .into(),
        }
    }

    fn tab_title_for_tile(&mut self, tiles: &Tiles<Pane>, tile_id: TileId) -> egui::WidgetText {
        match tiles.get(tile_id).expect("workspace tab tile exists") {
            Tile::Pane(pane) => self.tab_title_for_pane(pane),
            Tile::Container(Container::Tabs(_)) => "标签组".into(),
            Tile::Container(Container::Linear(_)) => "分栏".into(),
            Tile::Container(Container::Grid(_)) => "网格".into(),
        }
    }

    fn tab_bar_height(&self, style: &egui::Style) -> f32 {
        style.spacing.interact_size.y + 4.0
    }

    fn tab_bar_color(&self, visuals: &egui::Visuals) -> egui::Color32 {
        visuals.faint_bg_color
    }

    fn tab_bg_color(
        &self,
        visuals: &egui::Visuals,
        _: &Tiles<Pane>,
        _: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Color32 {
        if state.active {
            visuals.text_edit_bg_color()
        } else {
            egui::Color32::TRANSPARENT
        }
    }

    fn tab_outline_stroke(
        &self,
        visuals: &egui::Visuals,
        _: &Tiles<Pane>,
        _: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Stroke {
        if state.active {
            visuals.widgets.noninteractive.bg_stroke
        } else {
            egui::Stroke::NONE
        }
    }

    fn tab_text_color(
        &self,
        visuals: &egui::Visuals,
        _: &Tiles<Pane>,
        _: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Color32 {
        if state.active {
            visuals.text_color()
        } else {
            visuals.weak_text_color()
        }
    }

    fn resize_stroke(
        &self,
        ui: &egui::Ui,
        resize_id: egui::Id,
        resize_state: egui::HighlightState,
    ) -> egui::Stroke {
        ui.resize_line_stroke(
            resize_id,
            resize_state,
            ui.visuals().widgets.noninteractive.bg_stroke,
        )
    }

    fn drag_preview_stroke(&self, visuals: &egui::Visuals) -> egui::Stroke {
        egui::Stroke::new(1.5, visuals.hyperlink_color)
    }

    fn drag_preview_color(&self, visuals: &egui::Visuals) -> egui::Color32 {
        visuals.hyperlink_color.gamma_multiply(0.16)
    }

    fn is_tab_closable(&self, tiles: &Tiles<Pane>, tile_id: TileId) -> bool {
        matches!(tiles.get(tile_id), Some(Tile::Pane(Pane::Editor { .. })))
    }

    fn on_tab_close(&mut self, tiles: &mut Tiles<Pane>, tile_id: TileId) -> bool {
        if let Some(Tile::Pane(Pane::Editor { id, .. })) = tiles.get(tile_id) {
            self.output.close.push(*id);
        }
        // 保存成功或用户明确放弃修改后，才移除编辑器面板。
        false
    }

    fn on_edit(&mut self, _: egui_tiles::EditAction) {
        self.output.changed = true;
    }

    fn preview_dragged_panes(&self) -> bool {
        false
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions {
            all_panes_must_have_tabs: true,
            // Keep the preview split scoped to the map's region.
            join_nested_linear_containers: false,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn note_id(workspace: &Workspace, path: &Path) -> EditorId {
        workspace
            .tree
            .tiles
            .iter()
            .find_map(|(_, tile)| match tile {
                Tile::Pane(Pane::Editor { id, path: p, .. }) if p == path => Some(*id),
                _ => None,
            })
            .expect("note exists")
    }

    fn pane_rects(workspace: &mut Workspace) -> HashMap<String, egui::Rect> {
        let context = egui::Context::default();
        let mut rects = HashMap::new();
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                workspace.ui(ui, |ui, pane| {
                    let name = match pane {
                        Pane::Map => "map".to_owned(),
                        Pane::Preview => "preview".to_owned(),
                        Pane::Editor { path, .. } => path.to_string_lossy().into_owned(),
                    };
                    rects.insert(name, ui.max_rect());
                });
            },
        );
        output.textures_delta.clear();
        rects
    }

    #[test]
    fn preview_opens_beside_map_and_closing_reclaims_only_its_split() {
        let mut workspace = Workspace::default();
        let full_map = pane_rects(&mut workspace)["map"];
        workspace.set_preview_visible(true);
        let opened = pane_rects(&mut workspace);
        assert!((opened["map"].width() - 2.0 * opened["preview"].width()).abs() < 2.0);
        workspace.set_preview_visible(false);
        assert_eq!(pane_rects(&mut workspace)["map"], full_map);
        workspace.open("/notes/first.md".into(), DocumentKind::Note);
        workspace.open("/notes/second.md".into(), DocumentKind::Note);
        let root = workspace.tree.root.unwrap();
        let Some(Tile::Container(Container::Linear(split))) = workspace.tree.tiles.get_mut(root)
        else {
            panic!("map and editor groups are split");
        };
        split.shares.set_share(split.children[0], 3.0);
        split.shares.set_share(split.children[1], 2.0);
        let before = pane_rects(&mut workspace);
        let original_tiles =
            serde_json::to_value(workspace.snapshot()).unwrap()["tree"]["tiles"]["tiles"].clone();
        assert!(!before.contains_key("preview"));
        assert!(
            original_tiles
                .as_object()
                .unwrap()
                .values()
                .all(|tile| tile["Pane"] != "Preview")
        );

        workspace.activate_main_pane(MainPane::Preview);
        let opened = pane_rects(&mut workspace);
        assert!(opened["map"].right() <= opened["preview"].left());
        assert!((opened["map"].width() - 2.0 * opened["preview"].width()).abs() < 2.0);
        assert_eq!(opened["/notes/second.md"], before["/notes/second.md"]);
        assert!(opened["map"].width() < before["map"].width());

        workspace.set_preview_visible(false);
        assert_eq!(pane_rects(&mut workspace), before);
        assert_eq!(
            serde_json::to_value(workspace.snapshot()).unwrap()["tree"]["tiles"]["tiles"],
            original_tiles,
        );

        workspace.activate_main_pane(MainPane::Preview);
        assert_eq!(pane_rects(&mut workspace), opened);
        workspace.set_preview_visible(true);
        assert_eq!(pane_rects(&mut workspace), opened);
    }

    #[test]
    fn restoring_legacy_tabbed_or_docked_preview_reclaims_space_and_keeps_documents() {
        for legacy_tabs in [true, false] {
            let mut workspace = Workspace::default();
            let path = PathBuf::from("/missing/unsaved-note.md");
            workspace.open(path.clone(), DocumentKind::Note);
            let before = pane_rects(&mut workspace);
            if legacy_tabs {
                let map = workspace
                    .tree
                    .tiles
                    .iter()
                    .find_map(|(id, tile)| matches!(tile, Tile::Pane(Pane::Map)).then_some(*id))
                    .unwrap();
                let parent = workspace.tree.tiles.parent_of(map).unwrap();
                let preview = workspace.tree.tiles.insert_pane(Pane::Preview);
                let Some(Tile::Container(Container::Tabs(tabs))) =
                    workspace.tree.tiles.get_mut(parent)
                else {
                    panic!("legacy map and preview share tabs");
                };
                tabs.add_child(preview);
                tabs.active = Some(preview);
            } else {
                workspace.activate_main_pane(MainPane::Preview);
            }
            let saved = serde_json::to_vec(&workspace.snapshot()).unwrap();
            let state = serde_json::from_slice::<WorkspaceState>(&saved).unwrap();
            let mut restored = Workspace::restore(state);
            assert_eq!(pane_rects(&mut restored), before);
            assert!(restored.paths().eq([(path.as_path(), DocumentKind::Note)]));
            let saved = serde_json::to_vec(&restored.snapshot()).unwrap();
            let state = serde_json::from_slice::<WorkspaceState>(&saved).unwrap();
            assert_eq!(pane_rects(&mut Workspace::restore(state)), before);
        }
    }

    #[test]
    fn reopening_note_activates_existing_editor_without_losing_other_notes() {
        let mut workspace = Workspace::default();
        let first = PathBuf::from("/notes/first.md");
        let second = PathBuf::from("/notes/second.md");
        workspace.open(first.clone(), DocumentKind::Note);
        let original = note_id(&workspace, &first);
        workspace.open(second.clone(), DocumentKind::Note);
        workspace.open(first.clone(), DocumentKind::Note);
        assert_eq!(note_id(&workspace, &first), original);
        let first_tile = workspace
            .tree
            .tiles
            .iter()
            .find_map(|(tile, pane)| {
                matches!(pane, Tile::Pane(Pane::Editor { id, .. }) if *id == original)
                    .then_some(*tile)
            })
            .unwrap();
        let parent = workspace.tree.tiles.parent_of(first_tile).unwrap();
        let Some(Tile::Container(Container::Tabs(tabs))) = workspace.tree.tiles.get(parent) else {
            panic!("notes grouped as tabs");
        };
        assert_eq!(tabs.active, Some(first_tile));
        assert_eq!(tabs.children.len(), 2);
        assert_ne!(note_id(&workspace, &second), original);
    }

    #[test]
    fn closing_a_split_note_preserves_other_panes_and_reopen_gets_new_host() {
        let mut workspace = Workspace::default();
        workspace.set_preview_visible(true);
        let first = PathBuf::from("/notes/first.md");
        let second = PathBuf::from("/notes/second.md");
        workspace.open(first.clone(), DocumentKind::Note);
        workspace.open(second.clone(), DocumentKind::Note);
        let original = note_id(&workspace, &first);
        let sibling = note_id(&workspace, &second);
        // A user may move a note out of its tab group before closing it.
        let note = workspace
            .tree
            .tiles
            .iter()
            .find_map(|(tile, pane)| {
                matches!(pane, Tile::Pane(Pane::Editor { id, .. }) if *id == original)
                    .then_some(*tile)
            })
            .unwrap();
        let root = workspace.tree.root.unwrap();
        workspace.tree.move_tile_to_container(note, root, 0, false);
        workspace.close_editor(original);
        assert_eq!(note_id(&workspace, &second), sibling);
        assert!(
            workspace
                .tree
                .tiles
                .iter()
                .any(|(_, tile)| matches!(tile, Tile::Pane(Pane::Map)))
        );
        assert!(
            workspace
                .tree
                .tiles
                .iter()
                .any(|(_, tile)| matches!(tile, Tile::Pane(Pane::Preview)))
        );
        workspace.open(first.clone(), DocumentKind::Note);
        assert_ne!(note_id(&workspace, &first), original);
    }

    #[test]
    fn file_and_note_for_same_path_remain_independent() {
        let mut workspace = Workspace::default();
        let path = PathBuf::from("/documents/readme.md");
        workspace.open(path.clone(), DocumentKind::Note);
        workspace.open(path.clone(), DocumentKind::File);
        let documents: Vec<_> = workspace
            .tree
            .tiles
            .iter()
            .filter_map(|(_, tile)| match tile {
                Tile::Pane(Pane::Editor { id, kind, .. }) => Some((*id, *kind)),
                _ => None,
            })
            .collect();
        assert_eq!(documents.len(), 2);
        assert_ne!(documents[0].0, documents[1].0);
        assert!(
            documents
                .iter()
                .any(|(_, kind)| *kind == DocumentKind::Note)
        );
        assert!(
            documents
                .iter()
                .any(|(_, kind)| *kind == DocumentKind::File)
        );
    }

    #[test]
    fn persisted_workspace_rejects_dangling_root_and_preserves_missing_documents() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot = directory.path().join("workspace.json");
        let mut workspace = Workspace::default();
        workspace.open(directory.path().join("missing.txt"), DocumentKind::File);
        std::fs::write(
            &snapshot,
            serde_json::to_vec(&workspace.snapshot()).unwrap(),
        )
        .unwrap();
        let state: WorkspaceState =
            serde_json::from_slice(&std::fs::read(&snapshot).unwrap()).unwrap();
        let restored = Workspace::restore(state);
        let mut persisted = serde_json::to_value(restored.snapshot()).unwrap();
        assert!(persisted.to_string().contains("missing.txt"));
        persisted["tree"]["root"] = serde_json::json!(999999);
        std::fs::write(&snapshot, serde_json::to_vec(&persisted).unwrap()).unwrap();
        assert!(
            serde_json::from_slice::<WorkspaceState>(&std::fs::read(&snapshot).unwrap()).is_err()
        );
    }

    #[test]
    fn persisted_workspace_rejects_corrupt_topology_layout_and_document_identity() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot = directory.path().join("corrupt-workspace.json");
        let mut workspace = Workspace::default();
        workspace.open(directory.path().join("first.txt"), DocumentKind::File);
        workspace.open(directory.path().join("second.txt"), DocumentKind::File);
        let original = serde_json::to_value(workspace.snapshot()).unwrap();
        let root = original["tree"]["root"].as_u64().unwrap();
        let root_key = root.to_string();
        let tiles = original["tree"]["tiles"]["tiles"].as_object().unwrap();
        let editor_keys: Vec<_> = tiles
            .iter()
            .filter(|(_, tile)| tile["Pane"]["Editor"].is_object())
            .map(|(key, _)| key.clone())
            .collect();
        let editor = &editor_keys[0];
        let other_editor = &editor_keys[1];
        let tab_key = tiles
            .iter()
            .find(|(_, tile)| tile["Container"]["Tabs"].is_object())
            .map(|(key, _)| key.clone())
            .unwrap();
        let mut cases = Vec::new();
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][other_editor]["Pane"]["Editor"]["id"] =
            original["tree"]["tiles"]["tiles"][editor]["Pane"]["Editor"]["id"].clone();
        cases.push(("duplicate editor IDs", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][other_editor]["Pane"]["Editor"]["path"] =
            original["tree"]["tiles"]["tiles"][editor]["Pane"]["Editor"]["path"].clone();
        cases.push(("duplicate document path and kind", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["children"][0] =
            root.into();
        cases.push(("cycle", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["children"][0] = original
            ["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["children"][1]
            .clone();
        cases.push(("shared child", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["children"][0] =
            999.into();
        cases.push(("dangling child", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"]["999"] = serde_json::json!({"Pane": "Map"});
        cases.push(("disconnected tile", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][editor] = serde_json::json!({"Pane": "Map"});
        cases.push(("duplicate required main pane", value));
        let mut value = original.clone();
        for editor in &editor_keys {
            value["tree"]["tiles"]["tiles"][editor] = serde_json::json!({"Pane": "Preview"});
        }
        cases.push(("duplicate preview panes", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][&tab_key]["Container"]["Tabs"]["active"] = root.into();
        cases.push(("invalid active tab", value));
        let mut value = original.clone();
        value["tree"]["width"] = (-1).into();
        cases.push(("negative dimensions", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["shares"]["shares"] =
            serde_json::json!({editor: -1.0});
        cases.push(("negative split share", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["invisible"] = serde_json::json!([999]);
        cases.push(("dangling visibility reference", value));
        let mut value = original.clone();
        value["tree"]["height"] = serde_json::json!(f64::MAX);
        cases.push(("nonfinite decoded dimensions", value));
        let mut value = original.clone();
        value["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["shares"]["shares"] =
            serde_json::json!({editor: f64::MAX});
        cases.push(("nonfinite decoded split share", value));
        let mut value = original.clone();
        let children =
            original["tree"]["tiles"]["tiles"][&root_key]["Container"]["Linear"]["children"]
                .clone();
        value["tree"]["tiles"]["tiles"][&root_key]["Container"] = serde_json::json!({
            "Grid": {"children": children, "layout": {"Columns": usize::MAX},
                "col_shares": [], "row_shares": []}
        });
        cases.push(("excessive grid allocation", value));
        for (case, value) in cases {
            std::fs::write(&snapshot, serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(
                serde_json::from_slice::<WorkspaceState>(&std::fs::read(&snapshot).unwrap())
                    .is_err(),
                "accepted {case}"
            );
        }
    }

    #[test]
    fn workspace_reports_only_effective_layout_changes() {
        fn frame(workspace: &mut Workspace, context: &egui::Context) -> bool {
            let mut changed = false;
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                changed |= workspace.ui(ui, |_, _| {}).changed;
            });
            output.textures_delta.clear();
            changed
        }
        let context = egui::Context::default();
        let mut workspace = Workspace::default();
        frame(&mut workspace, &context);
        assert!(!frame(&mut workspace, &context));
        workspace.set_preview_visible(false);
        assert!(!frame(&mut workspace, &context));
        workspace.open(PathBuf::from("/missing/file.txt"), DocumentKind::File);
        assert!(frame(&mut workspace, &context));
        assert!(!frame(&mut workspace, &context));
        workspace.open(PathBuf::from("/missing/file.txt"), DocumentKind::File);
        assert!(!frame(&mut workspace, &context));
        workspace.activate_main_pane(MainPane::Preview);
        assert!(frame(&mut workspace, &context));
        workspace.activate_main_pane(MainPane::Preview);
        assert!(!frame(&mut workspace, &context));
        workspace.set_preview_visible(true);
        assert!(!frame(&mut workspace, &context));
        workspace.set_preview_visible(false);
        assert!(frame(&mut workspace, &context));
        workspace.set_preview_visible(false);
        assert!(!frame(&mut workspace, &context));
        workspace.close_editor(999);
        assert!(!frame(&mut workspace, &context));
    }
}

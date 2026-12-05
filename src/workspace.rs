//! 工作区布局由 egui 管理，所有编辑器都是可停靠的原生面板。
use std::{collections::HashMap, path::PathBuf};

use eframe::egui;
use egui_tiles::{
    Behavior, Container, SimplificationOptions, Tile, TileId, Tiles, Tree, UiResponse,
};

use crate::editor::{DocumentKind, EditorId};

pub enum Pane {
    Map,
    Preview,
    Editor {
        id: EditorId,
        path: PathBuf,
        kind: DocumentKind,
    },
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
}

#[derive(Default)]
pub struct WorkspaceFrame {
    pub close: Vec<EditorId>,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut tiles = Tiles::default();
        let map = tiles.insert_pane(Pane::Map);
        let preview = tiles.insert_pane(Pane::Preview);
        let root = tiles.insert_tab_tile(vec![map, preview]);
        Self {
            tree: Tree::new(egui::Id::unique("workspace"), root, tiles),
            next_editor: 1,
            titles: HashMap::new(),
        }
    }
}

impl Workspace {
    pub fn open(&mut self, path: PathBuf, kind: DocumentKind) {
        if self.tree.make_active(|_, tile| matches!(tile, Tile::Pane(Pane::Editor { path: p, kind: k, .. }) if p == &path && *k == kind)) {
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
        self.tree.make_active(|tile_id, _| tile_id == note);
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
        }
    }

    pub fn activate_editor(&mut self, editor: EditorId) {
        self.tree.make_active(
            |_, tile| matches!(tile, Tile::Pane(Pane::Editor { id, .. }) if *id == editor),
        );
    }

    pub fn activate_main_pane(&mut self, pane: MainPane) {
        self.tree.make_active(|_, tile| {
            matches!(
                (pane, tile),
                (MainPane::Map, Tile::Pane(Pane::Map))
                    | (MainPane::Preview, Tile::Pane(Pane::Preview))
            )
        });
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
            output: WorkspaceFrame::default(),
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

    fn preview_dragged_panes(&self) -> bool {
        false
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions {
            all_panes_must_have_tabs: true,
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
}

use std::path::PathBuf;

use crate::{settings::Preferences, workspace::WorkspaceState};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SessionState {
    pub root: PathBuf,
    pub ui_scale: f32,
    #[serde(default)]
    pub preferences: Preferences,
    pub workspace: WorkspaceState,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Envelope {
    version: u32,
    state: SessionState,
}

pub struct SessionStore {
    path: PathBuf,
    previous: Option<String>,
    loaded: bool,
    blocked: Option<String>,
}

pub fn default_path() -> Result<PathBuf, String> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(variable)
        .filter(|home| !home.is_empty())
        .ok_or_else(|| format!("{variable} is not set; cannot locate session configuration"))?;
    Ok(PathBuf::from(home).join(".filemindmap/session.json"))
}

impl SessionStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            previous: None,
            loaded: false,
            blocked: None,
        }
    }

    pub fn load(&mut self) -> Result<Option<SessionState>, String> {
        let result = self.read();
        self.loaded = result.is_ok();
        self.blocked = result.as_ref().err().cloned();
        result
    }

    fn read(&mut self) -> Result<Option<SessionState>, String> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.previous = None;
                return Ok(None);
            }
            Err(error) => {
                return Err(format!(
                    "Cannot read session {}: {error}",
                    self.path.display()
                ));
            }
        };
        let envelope: Envelope = serde_json::from_str(&text)
            .map_err(|error| format!("Invalid session configuration: {error}"))?;
        if envelope.version != 1 {
            return Err(format!("Unsupported session version: {}", envelope.version));
        }
        validate_state(&envelope.state)?;
        self.previous = Some(text);
        Ok(Some(envelope.state))
    }

    pub fn save(&mut self, state: &SessionState) -> Result<(), String> {
        if let Some(error) = &self.blocked {
            return Err(format!(
                "Session saving blocked until explicit backup/reset: {error}"
            ));
        }
        if !self.loaded {
            self.load()?;
        }
        let text = encode(state)?;
        self.write(&text, self.previous.as_deref().map(str::as_bytes))?;
        self.previous = Some(text);
        Ok(())
    }

    fn write(&self, text: &str, expected: Option<&[u8]>) -> Result<(), String> {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Cannot create session directory: {error}"))?;
        }
        let result = match expected {
            Some(expected) => crate::file_io::atomic_write_text(&self.path, text, Some(expected)),
            None => crate::file_io::atomic_create_text(&self.path, text),
        };
        result.map_err(|error| format!("Cannot save session {}: {error}", self.path.display()))
    }

    pub fn backup_and_reset(&mut self, state: &SessionState) -> Result<PathBuf, String> {
        use std::io::Write;
        let text = encode(state)?;
        let original = std::fs::read(&self.path)
            .map_err(|error| format!("Cannot read original session for backup: {error}"))?;
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let mut backup = tempfile::Builder::new()
            .prefix("session-backup-")
            .suffix(".json")
            .tempfile_in(parent)
            .map_err(|error| format!("Cannot create session backup: {error}"))?;
        backup
            .write_all(&original)
            .and_then(|()| backup.as_file().sync_all())
            .map_err(|error| format!("Cannot write session backup: {error}"))?;
        let (_, backup_path) = backup
            .keep()
            .map_err(|error| format!("Cannot retain session backup: {error}"))?;
        self.write(&text, Some(&original)).map_err(|error| {
            format!(
                "{error}; original backup retained at {}",
                backup_path.display()
            )
        })?;
        self.previous = Some(text);
        self.loaded = true;
        self.blocked = None;
        Ok(backup_path)
    }
}

fn validate_state(state: &SessionState) -> Result<(), String> {
    if !state.ui_scale.is_finite() || !(0.8..=2.0).contains(&state.ui_scale) {
        return Err("Invalid session UI scale; expected 0.8 through 2.0".into());
    }
    state.preferences.validate()
}

fn encode(state: &SessionState) -> Result<String, String> {
    validate_state(state)?;
    #[derive(serde::Serialize)]
    struct BorrowedEnvelope<'a> {
        version: u32,
        state: &'a SessionState,
    }
    serde_json::to_string_pretty(&BorrowedEnvelope { version: 1, state })
        .map_err(|error| format!("Cannot serialize session: {error}"))
}

#[cfg(test)]
mod tests {
    fn state(root: &std::path::Path) -> SessionState {
        SessionState {
            root: root.to_owned(),
            ui_scale: 1.0,
            preferences: Preferences::default(),
            workspace: crate::workspace::Workspace::default().snapshot(),
        }
    }

    #[test]
    fn legacy_v1_without_preferences_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let state = state(dir.path());
        SessionStore::new(path.clone()).save(&state).unwrap();
        let mut legacy: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        legacy["state"]
            .as_object_mut()
            .unwrap()
            .remove("preferences");
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let loaded = SessionStore::new(path).load().unwrap().unwrap();
        assert_eq!(loaded.preferences, Preferences::default());
        assert_eq!(loaded.root, state.root);
        assert_eq!(loaded.ui_scale, state.ui_scale);
    }

    #[test]
    fn legacy_preferences_without_style_preserve_explicit_brightness() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        for theme in [
            crate::settings::ThemeSel::Dark,
            crate::settings::ThemeSel::Light,
            crate::settings::ThemeSel::System,
        ] {
            let mut state = state(dir.path());
            state.preferences = Preferences {
                theme,
                style: crate::settings::StyleSel::Neutral,
                watch_on: false,
                show_hidden: true,
                max_children: 37,
                editor: crate::settings::EditorPreferences {
                    wrap: false,
                    font_size: 19.0,
                },
            };
            SessionStore::new(path.clone()).save(&state).unwrap();
            let mut legacy: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            legacy["state"]["preferences"]
                .as_object_mut()
                .unwrap()
                .remove("style");
            std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();

            let loaded = SessionStore::new(path.clone()).load().unwrap().unwrap();
            assert_eq!(
                loaded.preferences,
                Preferences {
                    style: crate::settings::StyleSel::HandDrawn,
                    ..state.preferences
                },
            );
            assert_eq!(loaded.root, state.root);
            assert_eq!(loaded.ui_scale, state.ui_scale);
        }
    }

    #[test]
    fn nondefault_preferences_roundtrip_through_public_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut state = state(dir.path());
        state.preferences = Preferences {
            theme: crate::settings::ThemeSel::Dark,
            style: crate::settings::StyleSel::Neutral,
            watch_on: false,
            show_hidden: true,
            max_children: 120,
            editor: crate::settings::EditorPreferences {
                wrap: false,
                font_size: 24.0,
            },
        };
        for (style, encoded) in [
            (crate::settings::StyleSel::Neutral, "neutral"),
            (crate::settings::StyleSel::HandDrawn, "hand_drawn"),
        ] {
            state.preferences.style = style;
            SessionStore::new(path.clone()).save(&state).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["state"]["preferences"]["style"], encoded);
            let loaded = SessionStore::new(path.clone()).load().unwrap().unwrap();
            assert_eq!(loaded.preferences, state.preferences);
        }
    }

    #[test]
    fn invalid_incoming_and_outgoing_preferences_preserve_session_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let valid = state(dir.path());
        let mut store = SessionStore::new(path.clone());
        store.save(&valid).unwrap();
        let original = std::fs::read(&path).unwrap();
        let mut invalid_preferences = Vec::new();
        for max_children in [3, 121] {
            invalid_preferences.push(Preferences {
                max_children,
                ..Preferences::default()
            });
        }
        for font_size in [9.99, 24.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            invalid_preferences.push(Preferences {
                editor: crate::settings::EditorPreferences {
                    font_size,
                    ..Default::default()
                },
                ..Preferences::default()
            });
        }

        for preferences in invalid_preferences {
            let invalid = SessionState {
                preferences,
                ..valid.clone()
            };
            assert!(store.save(&invalid).is_err());
            assert!(store.backup_and_reset(&invalid).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);

            let mut incoming: serde_json::Value = serde_json::from_slice(&original).unwrap();
            incoming["state"]["preferences"] = serde_json::to_value(preferences).unwrap();
            let incoming_bytes = serde_json::to_vec_pretty(&incoming).unwrap();
            std::fs::write(&path, &incoming_bytes).unwrap();
            let mut incoming_store = SessionStore::new(path.clone());
            assert!(incoming_store.load().is_err());
            assert!(incoming_store.save(&valid).is_err());
            assert!(incoming_store.backup_and_reset(&invalid).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), incoming_bytes);
            let backup = incoming_store.backup_and_reset(&valid).unwrap();
            assert_eq!(std::fs::read(backup).unwrap(), incoming_bytes);
            assert_eq!(
                SessionStore::new(path.clone())
                    .load()
                    .unwrap()
                    .unwrap()
                    .preferences,
                valid.preferences,
            );
            std::fs::write(&path, &original).unwrap();
        }
    }

    #[test]
    fn explicit_reload_unblocks_corrected_or_removed_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut state = state(dir.path());
        for corrected in [true, false] {
            std::fs::write(&path, b"invalid configuration").unwrap();
            let mut store = SessionStore::new(path.clone());
            assert!(store.load().is_err());
            assert!(store.save(&state).is_err());
            if corrected {
                std::fs::write(
                    &path,
                    serde_json::to_vec(&Envelope {
                        version: 1,
                        state: state.clone(),
                    })
                    .unwrap(),
                )
                .unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
            assert_eq!(store.load().unwrap().is_some(), corrected);
            state.ui_scale = 1.5;
            store.save(&state).unwrap();
            assert_eq!(
                SessionStore::new(path.clone())
                    .load()
                    .unwrap()
                    .unwrap()
                    .ui_scale,
                1.5,
            );
        }
    }

    #[test]
    fn invalid_configuration_requires_explicit_byte_preserving_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let state = state(dir.path());
        let valid = serde_json::to_value(Envelope {
            version: 1,
            state: state.clone(),
        })
        .unwrap();
        let mut future = valid.clone();
        future["version"] = 2.into();
        let mut scale = valid;
        scale["state"]["ui_scale"] = 0.5.into();
        for original in [
            b"{broken".to_vec(),
            vec![0xff, 0xfe, 0x00],
            serde_json::to_vec(&future).unwrap(),
            serde_json::to_vec(&scale).unwrap(),
        ] {
            std::fs::write(&path, &original).unwrap();
            let mut store = SessionStore::new(path.clone());
            assert!(store.save(&state).is_err());
            assert!(store.load().is_err());
            assert!(store.save(&state).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);
            let backup = store.backup_and_reset(&state).unwrap();
            assert_ne!(backup, path);
            assert_eq!(std::fs::read(backup).unwrap(), original);
            assert_eq!(
                SessionStore::new(path.clone())
                    .load()
                    .unwrap()
                    .unwrap()
                    .root,
                state.root
            );
        }
    }

    #[test]
    fn missing_session_conflicts_with_external_creation_until_explicit_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut store = SessionStore::new(path.clone());
        assert!(store.load().unwrap().is_none());
        let local = state(&dir.path().join("local"));
        let mut external = state(&dir.path().join("external"));
        external.ui_scale = 1.5;
        SessionStore::new(path.clone()).save(&external).unwrap();
        let external_bytes = std::fs::read(&path).unwrap();

        assert!(store.save(&local).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), external_bytes);
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.root, external.root);
        assert_eq!(loaded.ui_scale, 1.5);
        store.save(&local).unwrap();
        let saved = SessionStore::new(path).load().unwrap().unwrap();
        assert_eq!(saved.root, local.root);
        assert_eq!(saved.ui_scale, 1.0);
    }

    #[test]
    fn external_edits_are_preserved_until_explicit_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut store = SessionStore::new(path.clone());
        let mut state = state(dir.path());
        store.save(&state).unwrap();
        state.ui_scale = 1.5;
        SessionStore::new(path.clone()).save(&state).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        state.ui_scale = 2.0;
        assert!(store.save(&state).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        store.load().unwrap();
        store.save(&state).unwrap();
        assert_eq!(store.load().unwrap().unwrap().ui_scale, 2.0);
    }

    #[test]
    fn unreadable_config_and_invalid_outgoing_scale_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::create_dir(&path).unwrap();
        let mut store = SessionStore::new(path.clone());
        let mut state = state(dir.path());
        assert!(store.load().is_err());
        assert!(store.save(&state).is_err());
        assert!(path.is_dir());
        std::fs::remove_dir(&path).unwrap();
        let mut store = SessionStore::new(path.clone());
        store.save(&state).unwrap();
        let original = std::fs::read(&path).unwrap();
        for scale in [f32::NAN, f32::INFINITY, 0.79, 2.01] {
            state.ui_scale = scale;
            assert!(store.save(&state).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }

    #[cfg(unix)]
    #[test]
    fn readonly_reset_retains_backup_without_replacing_original() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut store = SessionStore::new(path.clone());
        let state = state(dir.path());
        store.save(&state).unwrap();
        let original = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(store.save(&state).is_err());
        assert!(
            store
                .backup_and_reset(&state)
                .unwrap_err()
                .contains("backup retained")
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let backup = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|entry| entry != &path)
            .unwrap();
        assert_eq!(std::fs::read(backup).unwrap(), original);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    use super::*;

    #[test]
    fn missing_session_roundtrips_through_public_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config/session.json");
        let mut store = SessionStore::new(path.clone());
        assert!(store.load().unwrap().is_none());
        let state = SessionState {
            root: dir.path().join("documents"),
            ui_scale: 1.25,
            preferences: Preferences::default(),
            workspace: crate::workspace::Workspace::default().snapshot(),
        };
        store.save(&state).unwrap();
        let loaded = SessionStore::new(path).load().unwrap().unwrap();
        assert_eq!(loaded.root, state.root);
        assert_eq!(loaded.ui_scale, 1.25);
    }
}

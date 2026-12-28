//! Custom skin pack loader, validator, and ZIP importer (DESIGN.md Section 8.3).
//!
//! Combines the built-in `default-whale` manifest embedded at compile time with installed
//! user skin packs under `<AppData>/skins/<skin_id>/skin.json`, resolving relative asset paths
//! to absolute filesystem paths for Tauri's scoped `asset:` protocol.

use std::fs;
use std::path::{Path, PathBuf};

use deepdeep_core::skin::{
    extract_skin_zip_safely, validate_skin_manifest, SkinError, SkinManifest,
};
use thiserror::Error;
use tracing::warn;

const BUILTIN_DEFAULT_WHALE_JSON: &str = include_str!("../../skins/default-whale/skin.json");

#[derive(Debug, Error)]
pub enum SkinLoaderError {
    #[error("skin pack error: {0}")]
    Skin(#[from] SkinError),
    #[error("skin `{0}` not found")]
    NotFound(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Manages built-in and user-installed mascot skin packs.
#[derive(Debug, Clone)]
pub struct SkinLoader {
    skins_dir: PathBuf,
}

impl SkinLoader {
    pub fn new(skins_dir: impl Into<PathBuf>) -> Self {
        Self {
            skins_dir: skins_dir.into(),
        }
    }

    /// Returns the built-in `default-whale` manifest validated against `deepdeep-core`.
    pub fn builtin_default_skin() -> SkinManifest {
        let manifest: SkinManifest = serde_json::from_str(BUILTIN_DEFAULT_WHALE_JSON)
            .expect("embedded skins/default-whale/skin.json must be valid JSON");
        validate_skin_manifest(&manifest)
            .expect("embedded skins/default-whale/skin.json must pass validation");
        manifest
    }

    /// Lists all available skins: built-in `default-whale` followed by valid user-installed packs.
    pub fn list_skins(&self) -> Vec<SkinManifest> {
        let mut skins = vec![Self::builtin_default_skin()];

        let Ok(entries) = fs::read_dir(&self.skins_dir) else {
            return skins;
        };

        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();

        for dir in dirs {
            let manifest_path = dir.join("skin.json");
            if !manifest_path.is_file() {
                continue;
            }
            match load_installed_skin(&dir, &manifest_path) {
                Ok(manifest) => {
                    if manifest.id != "default-whale" {
                        skins.push(manifest);
                    }
                }
                Err(err) => {
                    warn!(path = %manifest_path.display(), error = %err, "skipping invalid skin pack");
                }
            }
        }

        skins
    }

    /// Looks up one skin manifest by `skin_id`.
    pub fn get_skin(&self, skin_id: &str) -> Result<SkinManifest, SkinLoaderError> {
        self.list_skins()
            .into_iter()
            .find(|s| s.id == skin_id)
            .ok_or_else(|| SkinLoaderError::NotFound(skin_id.to_string()))
    }

    /// Safely validates and extracts a `.ddskin` / `.zip` archive into `<AppData>/skins/<id>/`.
    pub fn import_skin_pack(&self, zip_path: &Path) -> Result<SkinManifest, SkinLoaderError> {
        let extracted = extract_skin_zip_safely(zip_path, &self.skins_dir)?;
        Ok(resolve_manifest_paths(
            extracted.manifest,
            &extracted.install_dir,
        ))
    }
}

fn load_installed_skin(
    install_dir: &Path,
    manifest_path: &Path,
) -> Result<SkinManifest, SkinLoaderError> {
    let raw = fs::read_to_string(manifest_path)?;
    let manifest: SkinManifest = serde_json::from_str(&raw).map_err(SkinError::from)?;
    validate_skin_manifest(&manifest)?;
    Ok(resolve_manifest_paths(manifest, install_dir))
}

fn resolve_manifest_paths(mut manifest: SkinManifest, install_dir: &Path) -> SkinManifest {
    let base = install_dir
        .canonicalize()
        .unwrap_or_else(|_| install_dir.to_path_buf());

    if let Some(preview) = manifest.preview.take() {
        manifest.preview = Some(resolve_asset_path(&base, &preview));
    }
    for asset in manifest.states.values_mut() {
        if let Some(src) = asset.src.take() {
            asset.src = Some(resolve_asset_path(&base, &src));
        }
    }
    for sfx_path in manifest.sfx.values_mut() {
        *sfx_path = resolve_asset_path(&base, sfx_path);
    }
    manifest
}

fn resolve_asset_path(base: &Path, raw: &str) -> String {
    if raw.is_empty()
        || raw.starts_with("builtin:")
        || raw.starts_with("http://")
        || raw.starts_with("https://")
        || raw.starts_with("data:")
        || raw.starts_with("asset:")
        || Path::new(raw).is_absolute()
    {
        return strip_windows_verbatim_prefix(raw);
    }
    let joined = base.join(raw);
    strip_windows_verbatim_prefix(&joined.to_string_lossy())
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::Write;

    use deepdeep_core::skin::{SkinAssetType, SkinSize, SkinStateAsset};
    use tempfile::tempdir;

    #[test]
    fn builtin_default_whale_loads_and_lists() {
        let dir = tempdir().unwrap();
        let loader = SkinLoader::new(dir.path().join("skins"));
        let skins = loader.list_skins();
        assert_eq!(skins.len(), 1);
        assert_eq!(skins[0].id, "default-whale");
        assert!(skins[0].states.contains_key("waiting_approval"));
        assert!(skins[0].states.contains_key("edge_peek"));
    }

    #[test]
    fn installed_skin_pack_loads_with_resolved_asset_paths() {
        let dir = tempdir().unwrap();
        let skins_dir = dir.path().join("skins");
        let custom_dir = skins_dir.join("coral-whale");
        fs::create_dir_all(custom_dir.join("assets")).unwrap();
        fs::write(custom_dir.join("assets/idle.webp"), b"RIFFwebp").unwrap();

        let mut states = BTreeMap::new();
        states.insert(
            "idle_sleep".into(),
            SkinStateAsset {
                asset_type: SkinAssetType::Webp,
                src: Some("assets/idle.webp".into()),
                frame_width: None,
                frame_height: None,
                frames: None,
                fps: None,
                loop_animation: true,
            },
        );
        let manifest = SkinManifest {
            schema_version: 1,
            id: "coral-whale".into(),
            name: "Coral Whale".into(),
            author: "Community".into(),
            version: "1.0.0".into(),
            renderer: "webp".into(),
            default_size: SkinSize::default(),
            anchor: "bottom-center".into(),
            preview: None,
            states,
            fallback_state: "idle_sleep".into(),
            dialogues: BTreeMap::new(),
            sfx: BTreeMap::new(),
        };
        let mut f = fs::File::create(custom_dir.join("skin.json")).unwrap();
        f.write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();

        let loader = SkinLoader::new(&skins_dir);
        let skins = loader.list_skins();
        assert_eq!(skins.len(), 2);
        let loaded = loader.get_skin("coral-whale").unwrap();
        let resolved_src = loaded.states["idle_sleep"].src.as_deref().unwrap();
        assert!(Path::new(resolved_src).is_absolute());
        assert!(resolved_src.ends_with("assets/idle.webp"));
    }
}

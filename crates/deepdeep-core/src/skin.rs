use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::debug;
use uuid::Uuid;
use zip::ZipArchive;

/// Maximum permitted total uncompressed size for an imported skin pack (30 MiB).
pub const MAX_SKIN_UNCOMPRESSED_BYTES: u64 = 30 * 1024 * 1024;
/// Maximum permitted entry count in a skin ZIP archive.
pub const MAX_SKIN_ENTRIES: usize = 256;
/// Current skin manifest schema version.
pub const SKIN_SCHEMA_VERSION: u16 = 1;

fn default_true() -> bool {
    true
}

fn default_anchor() -> String {
    "bottom-center".to_string()
}

fn default_renderer() -> String {
    "svg_rig".to_string()
}

#[derive(Debug, Error)]
pub enum SkinError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("invalid skin.json manifest: {0}")]
    Json(#[from] serde_json::Error),
    #[error("skin manifest validation failed: {0}")]
    Validation(String),
    #[error("unsafe archive path rejected (zip-slip protection): {0}")]
    ZipSlip(String),
    #[error("symlink entry rejected in skin archive: {0}")]
    SymlinkRejected(String),
    #[error("disallowed file type in skin archive: {0}")]
    DisallowedFileType(String),
    #[error("unsafe script or active content detected inside SVG file: {0}")]
    UnsafeSvgContent(String),
    #[error("skin archive exceeds maximum uncompressed size limit ({limit} bytes)")]
    SizeLimitExceeded { limit: u64 },
    #[error("skin archive exceeds maximum entry count ({limit})")]
    TooManyEntries { limit: usize },
    #[error("skin archive does not contain a valid skin.json manifest")]
    MissingManifest,
    #[error("referenced skin asset not found in archive: {0}")]
    MissingAsset(String),
}

/// Supported visual asset formats for custom skin packs (DESIGN.md Section 8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinAssetType {
    #[serde(alias = "svg-rig")]
    SvgRig,
    Spritesheet,
    Webp,
    Gif,
    Apng,
}

/// Default rendered dimensions for a mascot skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SkinSize {
    pub width: u32,
    pub height: u32,
}

impl Default for SkinSize {
    fn default() -> Self {
        Self {
            width: 72,
            height: 72,
        }
    }
}

/// Asset descriptor for a single mascot state inside `skin.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SkinStateAsset {
    #[serde(rename = "type")]
    pub asset_type: SkinAssetType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    #[serde(rename = "loop", default = "default_true")]
    pub loop_animation: bool,
}

/// Open skin pack manifest (`skin.json`) conforming to DESIGN.md Section 8.3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SkinManifest {
    pub schema_version: u16,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    pub version: String,
    #[serde(default = "default_renderer")]
    pub renderer: String,
    #[serde(default)]
    pub default_size: SkinSize,
    #[serde(default = "default_anchor")]
    pub anchor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub states: BTreeMap<String, SkinStateAsset>,
    pub fallback_state: String,
    #[serde(default)]
    pub dialogues: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub sfx: BTreeMap<String, String>,
}

/// Result returned when safely importing a `.ddskin` / `.zip` skin package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExtractedSkin {
    pub manifest: SkinManifest,
    pub install_dir: PathBuf,
}

/// Validates a parsed [`SkinManifest`] for schema compliance, safe IDs, valid asset paths,
/// and well-formed spritesheet geometry.
pub fn validate_skin_manifest(manifest: &SkinManifest) -> Result<(), SkinError> {
    if manifest.schema_version != SKIN_SCHEMA_VERSION {
        return Err(SkinError::Validation(format!(
            "unsupported schema_version {} (expected {})",
            manifest.schema_version, SKIN_SCHEMA_VERSION
        )));
    }

    if !is_valid_skin_id(&manifest.id) {
        return Err(SkinError::Validation(format!(
            "invalid skin id {:?}: must be 1..=64 ASCII [a-zA-Z0-9_-] characters",
            manifest.id
        )));
    }

    if manifest.name.trim().is_empty() {
        return Err(SkinError::Validation("skin name must not be empty".into()));
    }

    if manifest.version.trim().is_empty() {
        return Err(SkinError::Validation(
            "skin version must not be empty".into(),
        ));
    }

    if !(16..=512).contains(&manifest.default_size.width)
        || !(16..=512).contains(&manifest.default_size.height)
    {
        return Err(SkinError::Validation(format!(
            "default_size {}x{} out of permitted range 16..=512",
            manifest.default_size.width, manifest.default_size.height
        )));
    }

    if manifest.states.is_empty() {
        return Err(SkinError::Validation(
            "manifest must define at least one state".into(),
        ));
    }

    if !manifest.states.contains_key(&manifest.fallback_state) {
        return Err(SkinError::Validation(format!(
            "fallback_state {:?} does not exist in states map",
            manifest.fallback_state
        )));
    }

    if let Some(preview) = &manifest.preview {
        validate_safe_relative_asset_path(preview, &["png", "webp", "gif", "apng", "jpg", "jpeg"])?;
    }

    for (state_key, asset) in &manifest.states {
        if state_key.is_empty()
            || !state_key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(SkinError::Validation(format!(
                "invalid state key {:?}: expected snake_case identifier",
                state_key
            )));
        }

        match asset.asset_type {
            SkinAssetType::SvgRig => {
                if let Some(src) = &asset.src {
                    if !src.is_empty() {
                        if let Some(builtin_ref) = src.strip_prefix("builtin:") {
                            validate_builtin_asset_ref(builtin_ref)?;
                        } else {
                            validate_safe_relative_asset_path(src, &["svg"])?;
                        }
                    }
                }
            }
            SkinAssetType::Spritesheet => {
                let src = asset.src.as_deref().unwrap_or("");
                validate_safe_relative_asset_path(src, &["png", "webp"])?;
                for (field, val) in [
                    ("frame_width", asset.frame_width),
                    ("frame_height", asset.frame_height),
                    ("frames", asset.frames),
                    ("fps", asset.fps),
                ] {
                    if val.unwrap_or(0) == 0 {
                        return Err(SkinError::Validation(format!(
                            "spritesheet state {:?} requires positive {}",
                            state_key, field
                        )));
                    }
                }
            }
            SkinAssetType::Webp => {
                let src = asset.src.as_deref().unwrap_or("");
                validate_safe_relative_asset_path(src, &["webp"])?;
            }
            SkinAssetType::Gif => {
                let src = asset.src.as_deref().unwrap_or("");
                validate_safe_relative_asset_path(src, &["gif"])?;
            }
            SkinAssetType::Apng => {
                let src = asset.src.as_deref().unwrap_or("");
                validate_safe_relative_asset_path(src, &["apng", "png"])?;
            }
        }
    }

    for (sfx_key, sfx_path) in &manifest.sfx {
        if sfx_key.trim().is_empty() {
            return Err(SkinError::Validation("sfx key must not be empty".into()));
        }
        validate_safe_relative_asset_path(sfx_path, &["wav", "ogg", "mp3", "m4a"])?;
    }

    Ok(())
}

/// Safely extracts and validates a `.ddskin` / `.zip` skin package into `skins_root/<manifest.id>/`.
///
/// Security guarantees:
/// - Rejects any absolute path, backslash traversal, drive letter, null byte, symlink, or `..` (Zip Slip).
/// - Rejects `.js`, `.html`/`.htm`, executable, and non-allowlisted file types.
/// - Inspects `.svg` files and rejects any embedded `<script>`, event handler (`onload=`, `onclick=`, ...),
///   `javascript:` URI, `<foreignObject>`, `<iframe>`, `<object>`, or `<embed>`.
/// - Enforces an actual streamed uncompressed byte budget of [`MAX_SKIN_UNCOMPRESSED_BYTES`] (30 MiB)
///   and maximum entry count [`MAX_SKIN_ENTRIES`], preventing zip bombs with forged headers.
/// - Extracts atomically via a temporary staging folder inside `skins_root` so failed imports leave
///   no partial artifacts behind.
pub fn extract_skin_zip_safely(
    zip_path: &Path,
    skins_root: &Path,
) -> Result<ExtractedSkin, SkinError> {
    fs::create_dir_all(skins_root)?;

    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)?;

    if archive.len() > MAX_SKIN_ENTRIES {
        return Err(SkinError::TooManyEntries {
            limit: MAX_SKIN_ENTRIES,
        });
    }

    let staging_dir = skins_root.join(format!(".staging-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging_dir)?;
    let _cleanup = StagingCleanup::new(staging_dir.clone());

    let mut total_bytes_written: u64 = 0;

    for idx in 0..archive.len() {
        let entry = archive.by_index(idx)?;
        let raw_name = entry.name().to_string();

        // Check for symlinks encoded in POSIX mode bits.
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                return Err(SkinError::SymlinkRejected(raw_name));
            }
        }

        // Strict zip-slip validation on the raw archive name first.
        let rel_path = sanitize_zip_entry_path(&raw_name)?;
        if entry.enclosed_name().is_none() {
            return Err(SkinError::ZipSlip(raw_name));
        }

        // Skip macOS Finder metadata folders if present.
        if rel_path
            .components()
            .any(|c| matches!(c, Component::Normal(s) if s == "__MACOSX"))
        {
            continue;
        }

        let target_path = staging_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&target_path)?;
            continue;
        }

        // Validate file extension against strict allowlist and explicit script blocklist.
        validate_archive_file_extension(&rel_path)?;

        // Check declared size up front before allocating/reading.
        let declared_size = entry.size();
        if total_bytes_written.saturating_add(declared_size) > MAX_SKIN_UNCOMPRESSED_BYTES {
            return Err(SkinError::SizeLimitExceeded {
                limit: MAX_SKIN_UNCOMPRESSED_BYTES,
            });
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }

        // Read bounded bytes to defeat zip bombs with forged header sizes.
        let remaining_budget = MAX_SKIN_UNCOMPRESSED_BYTES - total_bytes_written;
        let mut buf = Vec::new();
        let mut limited_reader = entry.take(remaining_budget.saturating_add(1));
        limited_reader.read_to_end(&mut buf)?;

        if (buf.len() as u64) > remaining_budget {
            return Err(SkinError::SizeLimitExceeded {
                limit: MAX_SKIN_UNCOMPRESSED_BYTES,
            });
        }
        total_bytes_written = total_bytes_written.saturating_add(buf.len() as u64);

        // Scan SVG files for embedded scripts or active HTML/JS handlers.
        if is_extension(&rel_path, "svg") && svg_contains_unsafe_script(&buf) {
            return Err(SkinError::UnsafeSvgContent(raw_name));
        }

        fs::write(&target_path, &buf)?;
    }

    let skin_root = locate_skin_root(&staging_dir)?;
    let manifest_raw = fs::read_to_string(skin_root.join("skin.json"))?;
    let manifest: SkinManifest = serde_json::from_str(&manifest_raw)?;
    validate_skin_manifest(&manifest)?;

    verify_manifest_assets_exist(&skin_root, &manifest)?;

    let install_dir = skins_root.join(&manifest.id);
    if install_dir.exists() {
        fs::remove_dir_all(&install_dir)?;
    }

    // Move verified skin_root into final `<skins_root>/<manifest.id>` directory.
    if skin_root == staging_dir {
        fs::rename(&staging_dir, &install_dir)?;
    } else {
        fs::rename(&skin_root, &install_dir)?;
    }

    debug!(
        skin_id = %manifest.id,
        bytes = total_bytes_written,
        install_dir = %install_dir.display(),
        "extracted and validated skin package"
    );

    Ok(ExtractedSkin {
        manifest,
        install_dir,
    })
}

struct StagingCleanup {
    path: PathBuf,
}

impl StagingCleanup {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for StagingCleanup {
    fn drop(&mut self) {
        if self.path.exists() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn is_valid_skin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn validate_builtin_asset_ref(reference: &str) -> Result<(), SkinError> {
    if reference.is_empty()
        || reference.contains("..")
        || !reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'/')
    {
        return Err(SkinError::Validation(format!(
            "invalid builtin asset reference {:?}",
            reference
        )));
    }
    Ok(())
}

fn sanitize_zip_entry_path(raw_name: &str) -> Result<PathBuf, SkinError> {
    if raw_name.is_empty()
        || raw_name.contains('\0')
        || raw_name.starts_with('/')
        || raw_name.starts_with('\\')
        || raw_name.contains('\\')
    {
        return Err(SkinError::ZipSlip(raw_name.to_string()));
    }

    // Reject Windows drive prefixes such as `C:foo` or `C:/foo`.
    let bytes = raw_name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(SkinError::ZipSlip(raw_name.to_string()));
    }

    let mut clean = PathBuf::new();
    for component in Path::new(raw_name).components() {
        match component {
            Component::Normal(seg) => {
                if seg == ".." || seg == "." {
                    return Err(SkinError::ZipSlip(raw_name.to_string()));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SkinError::ZipSlip(raw_name.to_string()));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(SkinError::ZipSlip(raw_name.to_string()));
    }

    Ok(clean)
}

fn validate_safe_relative_asset_path(raw: &str, allowed_exts: &[&str]) -> Result<(), SkinError> {
    if raw.trim().is_empty() {
        return Err(SkinError::Validation("asset path must not be empty".into()));
    }
    let rel = sanitize_zip_entry_path(raw)?;
    let ext = rel
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    if !allowed_exts.iter().any(|allowed| *allowed == ext) {
        return Err(SkinError::DisallowedFileType(raw.to_string()));
    }
    Ok(())
}

fn validate_archive_file_extension(rel_path: &Path) -> Result<(), SkinError> {
    let ext = rel_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    // Explicitly reject script, HTML, and executable extensions, and enforce a tight allowlist.
    const ALLOWED_EXTENSIONS: &[&str] = &[
        "json", "png", "webp", "gif", "apng", "jpg", "jpeg", "svg", "wav", "ogg", "mp3", "m4a",
        "txt", "md",
    ];

    if ALLOWED_EXTENSIONS.contains(&ext.as_str()) {
        Ok(())
    } else {
        Err(SkinError::DisallowedFileType(
            rel_path.to_string_lossy().into_owned(),
        ))
    }
}

fn is_extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

fn svg_contains_unsafe_script(bytes: &[u8]) -> bool {
    static UNSAFE_SVG_REGEX: OnceLock<Regex> = OnceLock::new();
    let re = UNSAFE_SVG_REGEX.get_or_init(|| {
        Regex::new(concat!(
            r"(?is)",
            r"<\s*!(?:doctype|entity)\b|",
            r"<\s*(?:[a-z0-9_-]+\s*:\s*)?(?:script|foreignobject|iframe|object|embed|applet|meta|base)\b|",
            r"(?:java|vb)script\s*:|",
            r"data\s*:\s*(?:text/html|image/svg\+xml|application/)|",
            r"\bon[a-z]+\s*=|",
            r"attributename\s*=\s*[\x22']\s*(?:xlink\s*:\s*)?(?:href|on[a-z]+)"
        ))
        .expect("valid regex")
    });

    let raw = String::from_utf8_lossy(bytes);
    if re.is_match(&raw) {
        return true;
    }

    let decoded = decode_xml_numeric_entities(&raw);
    if re.is_match(&decoded) {
        return true;
    }

    // Also inspect with ASCII control/tab/newline characters stripped inside scheme tokens
    // (defeats obfuscated `java&#x09;script:` / `j\ta\nv\ra\x00script:`).
    let compact: String = decoded
        .chars()
        .filter(|c| !matches!(c, '\0'..='\x1f'))
        .collect();
    re.is_match(&compact)
}

fn decode_xml_numeric_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' && chars.peek() == Some(&'#') {
            let mut entity = String::new();
            let mut clone = chars.clone();
            clone.next(); // consume '#'
            let mut terminated = false;
            for c in clone.by_ref() {
                if c == ';' {
                    terminated = true;
                    break;
                }
                if entity.len() >= 10 || !(c.is_ascii_hexdigit() || c == 'x' || c == 'X') {
                    break;
                }
                entity.push(c);
            }
            if terminated && !entity.is_empty() {
                let parsed = if let Some(hex) = entity
                    .strip_prefix('x')
                    .or_else(|| entity.strip_prefix('X'))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    entity.parse::<u32>().ok()
                };
                if let Some(decoded_char) = parsed.and_then(char::from_u32) {
                    out.push(decoded_char);
                    chars = clone;
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

fn locate_skin_root(staging_dir: &Path) -> Result<PathBuf, SkinError> {
    if staging_dir.join("skin.json").is_file() {
        return Ok(staging_dir.to_path_buf());
    }

    let mut subdirs = Vec::new();
    for entry in fs::read_dir(staging_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        }
    }

    if subdirs.len() == 1 && subdirs[0].join("skin.json").is_file() {
        return Ok(subdirs.remove(0));
    }

    Err(SkinError::MissingManifest)
}

fn verify_manifest_assets_exist(
    skin_root: &Path,
    manifest: &SkinManifest,
) -> Result<(), SkinError> {
    let canonical_root = skin_root.canonicalize()?;

    let check_path = |rel: &str| -> Result<(), SkinError> {
        let candidate = skin_root.join(rel);
        if !candidate.is_file() {
            return Err(SkinError::MissingAsset(rel.to_string()));
        }
        let canonical = candidate.canonicalize()?;
        if !canonical.starts_with(&canonical_root) {
            return Err(SkinError::ZipSlip(rel.to_string()));
        }
        Ok(())
    };

    if let Some(preview) = &manifest.preview {
        check_path(preview)?;
    }
    for asset in manifest.states.values() {
        if let Some(src) = &asset.src {
            if !src.is_empty() && !src.starts_with("builtin:") {
                check_path(src)?;
            }
        }
    }
    for sfx in manifest.sfx.values() {
        check_path(sfx)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn sample_valid_manifest() -> SkinManifest {
        let mut states = BTreeMap::new();
        states.insert(
            "idle_sleep".into(),
            SkinStateAsset {
                asset_type: SkinAssetType::Webp,
                src: Some("assets/idle_sleep.webp".into()),
                frame_width: None,
                frame_height: None,
                frames: None,
                fps: None,
                loop_animation: true,
            },
        );
        states.insert(
            "exploring".into(),
            SkinStateAsset {
                asset_type: SkinAssetType::Spritesheet,
                src: Some("assets/exploring.png".into()),
                frame_width: Some(128),
                frame_height: Some(128),
                frames: Some(8),
                fps: Some(10),
                loop_animation: true,
            },
        );

        SkinManifest {
            schema_version: 1,
            id: "test-whale".into(),
            name: "Test Whale".into(),
            author: "DeepDeep".into(),
            version: "1.0.0".into(),
            renderer: "mixed".into(),
            default_size: SkinSize {
                width: 72,
                height: 72,
            },
            anchor: "bottom-center".into(),
            preview: None,
            states,
            fallback_state: "idle_sleep".into(),
            dialogues: BTreeMap::new(),
            sfx: BTreeMap::new(),
        }
    }

    fn build_zip(path: &Path, files: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, content) in files {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn manifest_validation_and_svg_rig_builtin_support() {
        let manifest = sample_valid_manifest();
        validate_skin_manifest(&manifest).unwrap();

        // Accepts both "svg_rig" and "svg-rig" plus builtin: refs used by default-whale/skin.json
        let json_builtin = r#"{
            "schema_version": 1,
            "id": "default-whale",
            "name": "深潜鲸鱼娘",
            "author": "DeepDeep Studio",
            "version": "1.0.0",
            "renderer": "svg-rig",
            "default_size": { "width": 72, "height": 72 },
            "anchor": "bottom-center",
            "states": {
                "idle_sleep": {
                    "type": "svg-rig",
                    "src": "builtin:default-whale/idle_sleep",
                    "loop": true
                }
            },
            "fallback_state": "idle_sleep"
        }"#;
        let parsed: SkinManifest = serde_json::from_str(json_builtin).unwrap();
        validate_skin_manifest(&parsed).unwrap();
        assert_eq!(
            serde_json::to_string(&SkinAssetType::SvgRig).unwrap(),
            "\"svg_rig\""
        );

        // Rejects missing fallback state
        let mut bad = manifest.clone();
        bad.fallback_state = "nonexistent".into();
        assert!(matches!(
            validate_skin_manifest(&bad),
            Err(SkinError::Validation(_))
        ));

        // Rejects invalid skin ID with path traversal
        let mut bad_id = manifest.clone();
        bad_id.id = "../evil".into();
        assert!(matches!(
            validate_skin_manifest(&bad_id),
            Err(SkinError::Validation(_))
        ));

        // Rejects spritesheet missing geometry
        let mut bad_sheet = manifest;
        bad_sheet.states.get_mut("exploring").unwrap().frames = None;
        assert!(matches!(
            validate_skin_manifest(&bad_sheet),
            Err(SkinError::Validation(_))
        ));
    }

    #[test]
    fn extract_valid_skin_zip_succeeds() {
        let dir = tempdir().unwrap();
        let zip_path = dir.path().join("valid.ddskin");
        let skins_root = dir.path().join("skins");

        let manifest = sample_valid_manifest();
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();

        build_zip(
            &zip_path,
            &[
                ("test-whale/skin.json", &manifest_bytes),
                ("test-whale/assets/idle_sleep.webp", b"RIFFfakewebp"),
                ("test-whale/assets/exploring.png", b"\x89PNGfakepng"),
            ],
        );

        let extracted = extract_skin_zip_safely(&zip_path, &skins_root).unwrap();
        assert_eq!(extracted.manifest.id, "test-whale");
        assert!(extracted.install_dir.join("skin.json").is_file());
        assert!(extracted
            .install_dir
            .join("assets/idle_sleep.webp")
            .is_file());
    }

    #[test]
    fn extract_rejects_zip_slip_relative_and_absolute_paths() {
        let dir = tempdir().unwrap();
        let skins_root = dir.path().join("skins");

        let zip_rel = dir.path().join("slip_rel.ddskin");
        build_zip(&zip_rel, &[("../escape.txt", b"pwned")]);
        assert!(matches!(
            extract_skin_zip_safely(&zip_rel, &skins_root),
            Err(SkinError::ZipSlip(_))
        ));

        let zip_abs = dir.path().join("slip_abs.ddskin");
        build_zip(&zip_abs, &[("/etc/passwd", b"pwned")]);
        assert!(matches!(
            extract_skin_zip_safely(&zip_abs, &skins_root),
            Err(SkinError::ZipSlip(_))
        ));
    }

    #[test]
    fn extract_rejects_js_html_and_scripted_svg() {
        let dir = tempdir().unwrap();
        let skins_root = dir.path().join("skins");
        let manifest_bytes = serde_json::to_vec(&sample_valid_manifest()).unwrap();

        let zip_js = dir.path().join("bad_js.ddskin");
        build_zip(
            &zip_js,
            &[
                ("skin.json", &manifest_bytes),
                ("assets/evil.js", b"alert(1)"),
            ],
        );
        assert!(matches!(
            extract_skin_zip_safely(&zip_js, &skins_root),
            Err(SkinError::DisallowedFileType(_))
        ));

        let zip_html = dir.path().join("bad_html.ddskin");
        build_zip(
            &zip_html,
            &[
                ("skin.json", &manifest_bytes),
                ("index.html", b"<html><script>alert(1)</script></html>"),
            ],
        );
        assert!(matches!(
            extract_skin_zip_safely(&zip_html, &skins_root),
            Err(SkinError::DisallowedFileType(_))
        ));

        let zip_svg_script = dir.path().join("bad_svg.ddskin");
        build_zip(
            &zip_svg_script,
            &[
                ("skin.json", &manifest_bytes),
                (
                    "assets/whale.svg",
                    b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>",
                ),
            ],
        );
        assert!(matches!(
            extract_skin_zip_safely(&zip_svg_script, &skins_root),
            Err(SkinError::UnsafeSvgContent(_))
        ));

        let zip_svg_onload = dir.path().join("bad_svg_onload.ddskin");
        build_zip(
            &zip_svg_onload,
            &[
                ("skin.json", &manifest_bytes),
                (
                    "assets/whale.svg",
                    b"<svg xmlns='http://www.w3.org/2000/svg' onload='fetch(1)'></svg>",
                ),
            ],
        );
        assert!(matches!(
            extract_skin_zip_safely(&zip_svg_onload, &skins_root),
            Err(SkinError::UnsafeSvgContent(_))
        ));
    }

    #[test]
    fn extract_rejects_oversized_uncompressed_zip() {
        let dir = tempdir().unwrap();
        let skins_root = dir.path().join("skins");
        let zip_big = dir.path().join("bomb.ddskin");

        // Highly compressible 31 MiB of zeros (tiny zip on disk, > 30 MiB uncompressed).
        let huge = vec![0u8; (MAX_SKIN_UNCOMPRESSED_BYTES as usize) + 1024];
        build_zip(&zip_big, &[("assets/big.png", &huge)]);

        assert!(matches!(
            extract_skin_zip_safely(&zip_big, &skins_root),
            Err(SkinError::SizeLimitExceeded { .. })
        ));
    }

    #[test]
    fn extract_accepts_clean_svg_and_rejects_windows_traversal() {
        let dir = tempdir().unwrap();
        let skins_root = dir.path().join("skins");

        let mut states = BTreeMap::new();
        states.insert(
            "idle_sleep".into(),
            SkinStateAsset {
                asset_type: SkinAssetType::SvgRig,
                src: Some("assets/whale.svg".into()),
                frame_width: None,
                frame_height: None,
                frames: None,
                fps: None,
                loop_animation: true,
            },
        );
        let manifest = SkinManifest {
            schema_version: 1,
            id: "clean-svg-whale".into(),
            name: "Clean SVG Whale".into(),
            author: "DeepDeep".into(),
            version: "1.0.0".into(),
            renderer: "svg_rig".into(),
            default_size: SkinSize::default(),
            anchor: "bottom-center".into(),
            preview: None,
            states,
            fallback_state: "idle_sleep".into(),
            dialogues: BTreeMap::new(),
            sfx: BTreeMap::new(),
        };
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();

        let zip_clean = dir.path().join("clean_svg.ddskin");
        build_zip(
            &zip_clean,
            &[
                ("skin.json", &manifest_bytes),
                (
                    "assets/whale.svg",
                    b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 72 72'><circle cx='36' cy='36' r='20'/></svg>",
                ),
            ],
        );
        let extracted = extract_skin_zip_safely(&zip_clean, &skins_root).unwrap();
        assert_eq!(extracted.manifest.id, "clean-svg-whale");
        assert!(extracted.install_dir.join("assets/whale.svg").is_file());

        let zip_backslash = dir.path().join("slip_backslash.ddskin");
        build_zip(&zip_backslash, &[("..\\evil.png", b"bad")]);
        assert!(matches!(
            extract_skin_zip_safely(&zip_backslash, &skins_root),
            Err(SkinError::ZipSlip(_))
        ));

        let zip_drive = dir.path().join("slip_drive.ddskin");
        build_zip(&zip_drive, &[("C:/evil.png", b"bad")]);
        assert!(matches!(
            extract_skin_zip_safely(&zip_drive, &skins_root),
            Err(SkinError::ZipSlip(_))
        ));
    }

    #[test]
    fn extract_rejects_svg_xss_bypasses() {
        let dir = tempdir().unwrap();
        let skins_root = dir.path().join("skins");
        let manifest_bytes = serde_json::to_vec(&sample_valid_manifest()).unwrap();

        let payloads: &[(&str, &[u8])] = &[
            (
                "ns_script",
                b"<svg xmlns:svg='http://www.w3.org/2000/svg'><svg:script>alert(1)</svg:script></svg>",
            ),
            (
                "xhtml_script",
                b"<svg xmlns:xhtml='http://www.w3.org/1999/xhtml'><xhtml:script>alert(1)</xhtml:script></svg>",
            ),
            (
                "ns_foreignobject",
                b"<svg><svg:foreignObject><div>hi</div></svg:foreignObject></svg>",
            ),
            (
                "doctype_entity",
                b"<!DOCTYPE svg [<!ENTITY xxe SYSTEM 'file:///etc/passwd'>]><svg>&xxe;</svg>",
            ),
            (
                "data_svg_uri",
                b"<svg><image href='data:image/svg+xml;base64,PHN2Zz4='/></svg>",
            ),
            (
                "entity_encoded_js",
                b"<svg><a xlink:href='&#x6a;avascript:alert(1)'><rect width='10' height='10'/></a></svg>",
            ),
            (
                "smil_set_href",
                b"<svg><a href='#'><set attributeName='xlink:href' to='javascript:alert(1)'/></a></svg>",
            ),
        ];

        for (label, svg_bytes) in payloads {
            let zip_path = dir.path().join(format!("xss_{label}.ddskin"));
            build_zip(
                &zip_path,
                &[
                    ("skin.json", &manifest_bytes),
                    ("assets/whale.svg", svg_bytes),
                ],
            );
            assert!(
                matches!(
                    extract_skin_zip_safely(&zip_path, &skins_root),
                    Err(SkinError::UnsafeSvgContent(_))
                ),
                "expected UnsafeSvgContent for payload {label}"
            );
        }
    }
}

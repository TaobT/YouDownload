//! Gestor de herramientas externas: yt-dlp, Deno y ffmpeg (PLAN.md §3.2).
//!
//! Hay dos carpetas de herramientas con la misma estructura y un `tools.json` cada una:
//! - **incluidas**: las que trae el instalador (`current\tools`) o, en desarrollo, `vendor\tools`;
//! - **actualizadas**: las que descarga la app (`%LocalAppData%\YouDownload\tools`).
//!
//! Cada versión vive en su propia subcarpeta (`yt-dlp/2026.12.12/yt-dlp.exe`), así que instalar
//! una versión nueva nunca pisa un ejecutable que esté en uso. Se usa siempre la versión más
//! nueva de las dos carpetas; ffmpeg y Deno pueden venir también del PATH del sistema.

mod install;
mod manager;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub use install::{Update, cleanup, find_update, install};
pub use manager::{Activity, ToolManager, ToolsState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    YtDlp,
    Deno,
    Ffmpeg,
}

impl Tool {
    pub const ALL: [Self; 3] = [Self::YtDlp, Self::Deno, Self::Ffmpeg];

    pub fn label(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "Deno",
            Self::Ffmpeg => "ffmpeg",
        }
    }

    pub fn exe_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp.exe",
            Self::Deno => "deno.exe",
            Self::Ffmpeg => "ffmpeg.exe",
        }
    }

    fn dir_name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Deno => "deno",
            Self::Ffmpeg => "ffmpeg",
        }
    }

    /// Cada cuánto se busca versión nueva automáticamente. ffmpeg apenas importa para extraer
    /// audio y pesa ~90 MB, así que solo se actualiza a mano.
    pub fn check_every(self) -> Option<Duration> {
        const DAY: u64 = 24 * 60 * 60;
        match self {
            Self::YtDlp => Some(Duration::from_secs(DAY)),
            Self::Deno => Some(Duration::from_secs(7 * DAY)),
            Self::Ffmpeg => None,
        }
    }
}

/// Canal de yt-dlp. Nightly recibe los arreglos para YouTube antes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Nightly,
}

// ---------------------------------------------------------------- tools.json

const MANIFEST: &str = "tools.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub tools: BTreeMap<Tool, Entry>,
    /// Última comprobación de actualizaciones, en segundos Unix.
    #[serde(default)]
    pub last_check: BTreeMap<Tool, u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub version: String,
    /// Ruta del ejecutable relativa a la carpeta del manifiesto, con `/`.
    pub path: String,
    pub sha256: String,
    /// Versión anterior, para volver atrás si la nueva falla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Box<Entry>>,
}

impl Entry {
    /// Ruta absoluta del ejecutable dentro de `dir`.
    pub fn exe(&self, dir: &Path) -> PathBuf {
        self.path.split('/').fold(dir.to_path_buf(), |p, part| p.join(part))
    }
}

impl Manifest {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(MANIFEST);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
                tracing::warn!("{} no es válido: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(MANIFEST);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &path).with_context(|| format!("no se pudo guardar {}", path.display()))
    }
}

// ---------------------------------------------------------------- versiones

/// Compara versiones por sus grupos de dígitos: `2026.12.12` < `2026.12.18.232715`, `v2.9.9` < `2.10.0`.
pub fn version_key(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap_or(u64::MAX))
        .collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    version_key(candidate) > version_key(current)
}

// ---------------------------------------------------------------- resolución

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Incluida en el instalador.
    Bundled,
    /// Descargada por la app.
    Updated,
    /// Encontrada en el PATH del sistema.
    System,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub exe: PathBuf,
    pub version: Option<String>,
    pub origin: Origin,
}

#[derive(Debug, Clone)]
pub struct ToolDirs {
    pub bundled: Option<PathBuf>,
    pub updated: PathBuf,
}

pub fn resolve_all(dirs: &ToolDirs) -> BTreeMap<Tool, Resolved> {
    let updated = Manifest::load(&dirs.updated);
    let bundled = dirs.bundled.as_deref().map(|d| (d, Manifest::load(d)));
    Tool::ALL
        .into_iter()
        .filter_map(|tool| {
            let mut candidates: Vec<Resolved> = Vec::new();
            let mut push = |dir: &Path, manifest: &Manifest, origin| {
                if let Some(entry) = manifest.tools.get(&tool) {
                    let exe = entry.exe(dir);
                    if exe.is_file() {
                        candidates.push(Resolved { exe, version: Some(entry.version.clone()), origin });
                    }
                }
            };
            push(&dirs.updated, &updated, Origin::Updated);
            if let Some((dir, manifest)) = &bundled {
                push(dir, manifest, Origin::Bundled);
            }
            let best = candidates
                .into_iter()
                .max_by_key(|r| version_key(r.version.as_deref().unwrap_or_default()));
            best.or_else(|| find_on_path(tool)).map(|r| (tool, r))
        })
        .collect()
}

/// El yt-dlp del sistema no se usa: si se instaló con pip suele faltarle EJS y YouTube va a medias.
fn find_on_path(tool: Tool) -> Option<Resolved> {
    if tool == Tool::YtDlp {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(tool.exe_name()))
        .find(|exe| exe.is_file() && (tool != Tool::Ffmpeg || exe.with_file_name("ffprobe.exe").is_file()))
        .map(|exe| Resolved { exe, version: None, origin: Origin::System })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ordering() {
        assert!(is_newer("2026.12.18.232715", "2026.12.12"));
        assert!(is_newer("2026.12.12", "2026.10.26"));
        assert!(is_newer("2.10.0", "v2.9.9"));
        assert!(!is_newer("2026.12.12", "2026.12.12"));
        assert!(!is_newer("2026.12.12", "2026.12.18.232715"));
    }

    #[test]
    fn manifest_roundtrip_uses_kebab_keys() {
        let mut m = Manifest::default();
        m.tools.insert(
            Tool::YtDlp,
            Entry { version: "2026.12.12".into(), path: "yt-dlp/2026.12.12/yt-dlp.exe".into(), sha256: "ab".into(), previous: None },
        );
        m.last_check.insert(Tool::Deno, 42);
        let json = serde_json::to_string(&m).unwrap();
        assert!(json.contains("\"yt-dlp\""), "{json}");
        let back: Manifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tools[&Tool::YtDlp].version, "2026.12.12");
        assert_eq!(back.last_check[&Tool::Deno], 42);
    }

    #[test]
    fn newest_of_bundled_and_updated_wins() {
        let root = std::env::temp_dir().join(format!("youdownload-tools-{}", std::process::id()));
        let (bundled, updated) = (root.join("bundled"), root.join("updated"));
        let make = |dir: &Path, version: &str| {
            let rel = format!("yt-dlp/{version}/yt-dlp.exe");
            std::fs::create_dir_all(dir.join(&rel).parent().unwrap()).unwrap();
            std::fs::write(dir.join(&rel), b"exe").unwrap();
            let mut m = Manifest::default();
            m.tools.insert(Tool::YtDlp, Entry { version: version.into(), path: rel, sha256: String::new(), previous: None });
            m.save(dir).unwrap();
        };
        make(&bundled, "2026.12.12");
        make(&updated, "2026.11.01");
        let dirs = ToolDirs { bundled: Some(bundled.clone()), updated: updated.clone() };
        let r = &resolve_all(&dirs)[&Tool::YtDlp];
        assert_eq!(r.origin, Origin::Bundled);
        assert_eq!(r.version.as_deref(), Some("2026.12.12"));

        make(&updated, "2026.12.18.232715");
        let r = &resolve_all(&dirs)[&Tool::YtDlp];
        assert_eq!(r.origin, Origin::Updated);
        let _ = std::fs::remove_dir_all(&root);
    }
}

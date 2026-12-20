//! Dónde guarda la app cada cosa (ver PLAN.md §3.4 y §3.6).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub const APP_ID: &str = "YouDownload";

/// En desarrollo se usan carpetas aparte: `%LocalAppData%\YouDownload` es también donde Velopack
/// instala la app, y el instalador se niega a usar una carpeta que ya existe. Así, además, la cola
/// y los ajustes de pruebas no se mezclan con los de la app instalada.
fn folder_name(kind: InstallKind) -> &'static str {
    if kind == InstallKind::Dev { "YouDownload-dev" } else { APP_ID }
}

/// Archivos que activan el modo portable si están junto al ejecutable
/// (o junto a la carpeta `current\` de Velopack).
const PORTABLE_MARKERS: [&str; 2] = ["portable.txt", ".portable"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// Instalada con Setup.exe de Velopack.
    Installed,
    /// Descomprimida desde Portable.zip o marcada con `portable.txt`.
    Portable,
    /// Ejecutada desde `cargo run` u otra carpeta suelta.
    Dev,
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub kind: InstallKind,
    /// Carpeta del ejecutable (en una instalación, `…\current`).
    pub exe_dir: PathBuf,
    /// Ajustes, historial y cola. Sobreviven a actualizaciones y desinstalaciones.
    pub data_dir: PathBuf,
    /// Herramientas actualizadas, logs y caché. Se borran al desinstalar.
    pub local_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let exe = std::env::current_exe().context("no se pudo localizar el ejecutable")?;
        let exe_dir = exe.parent().context("el ejecutable no tiene carpeta")?;
        // Velopack instala el .exe real en `<raíz>\current\`.
        let velopack_root = (exe_dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("current")))
            .then(|| exe_dir.parent())
            .flatten();

        let portable_root = [Some(exe_dir), velopack_root]
            .into_iter()
            .flatten()
            .find(|dir| PORTABLE_MARKERS.iter().any(|m| dir.join(m).exists()));

        let paths = if let Some(root) = portable_root {
            let data = root.join("data");
            Self { kind: InstallKind::Portable, exe_dir: exe_dir.to_path_buf(), data_dir: data.clone(), local_dir: data }
        } else {
            let base = directories::BaseDirs::new().context("no se encontró la carpeta del usuario")?;
            let kind = if velopack_root.is_some() { InstallKind::Installed } else { InstallKind::Dev };
            Self {
                kind,
                exe_dir: exe_dir.to_path_buf(),
                data_dir: base.config_dir().join(folder_name(kind)),
                local_dir: base.data_local_dir().join(folder_name(kind)),
            }
        };

        for dir in [&paths.data_dir, &paths.local_dir, &paths.logs_dir()] {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("no se pudo crear la carpeta {}", dir.display()))?;
        }
        Ok(paths)
    }

    pub fn config_file(&self) -> PathBuf {
        self.data_dir.join("config.toml")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.local_dir.join("logs")
    }

    /// La cola de descargas, para retomarla al volver a abrir la app.
    pub fn queue_file(&self) -> PathBuf {
        self.data_dir.join("queue.json")
    }

    /// Archivos a medio descargar: una carpeta por trabajo.
    pub fn temp_dir(&self) -> PathBuf {
        self.local_dir.join("temp")
    }

    /// Herramientas que descarga la app.
    pub fn tools_dir(&self) -> PathBuf {
        self.local_dir.join("tools")
    }

    /// Herramientas incluidas: `tools\` junto al ejecutable o, en desarrollo, `vendor\tools` del
    /// repositorio, que rellena `cargo run --bin fetch-tools`. El instalador ya no las lleva
    /// (Defender marcaba el Setup.exe con ellas dentro): la app las descarga en el primer arranque.
    pub fn bundled_tools_dir(&self) -> Option<PathBuf> {
        let next_to_exe = self.exe_dir.join("tools");
        if next_to_exe.is_dir() {
            return Some(next_to_exe);
        }
        let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor").join("tools");
        (self.kind == InstallKind::Dev && vendor.is_dir()).then_some(vendor)
    }

    pub fn tool_dirs(&self) -> crate::tools::ToolDirs {
        crate::tools::ToolDirs { bundled: self.bundled_tools_dir(), updated: self.tools_dir() }
    }
}

/// Carpeta de música del usuario, o la carpeta personal si no existe.
pub fn default_output_dir() -> PathBuf {
    let dirs = directories::UserDirs::new();
    let base = dirs
        .as_ref()
        .and_then(|d| d.audio_dir().map(Path::to_path_buf))
        .or_else(|| dirs.as_ref().map(|d| d.home_dir().to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_ID)
}

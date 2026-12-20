//! Ajustes del usuario, guardados en `config.toml`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths;
use crate::tools::Channel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Tema del sistema",
            Self::Light => "Tema claro",
            Self::Dark => "Tema oscuro",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    #[default]
    Mp3,
    M4a,
    Opus,
    Flac,
    Wav,
    Ogg,
    /// La pista de audio tal cual la sirve YouTube, sin recodificar.
    Original,
}

impl AudioFormat {
    pub const ALL: [Self; 7] =
        [Self::Mp3, Self::M4a, Self::Opus, Self::Flac, Self::Wav, Self::Ogg, Self::Original];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3",
            Self::M4a => "M4A (AAC)",
            Self::Opus => "Opus",
            Self::Flac => "FLAC",
            Self::Wav => "WAV",
            Self::Ogg => "OGG (Vorbis)",
            Self::Original => "Original sin recodificar",
        }
    }

    /// Sin pérdida o sin recodificar: la calidad no se puede elegir. Opus tampoco: YouTube ya lo
    /// sirve en Opus y yt-dlp lo guarda tal cual, sin recodificar (es la mejor calidad posible).
    pub fn has_quality(self) -> bool {
        !matches!(self, Self::Opus | Self::Flac | Self::Wav | Self::Original)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AudioQuality {
    /// VBR de máxima calidad (`--audio-quality 0`).
    #[default]
    Best,
    K320,
    K256,
    K192,
    K128,
}

impl AudioQuality {
    pub const ALL: [Self; 5] = [Self::Best, Self::K320, Self::K256, Self::K192, Self::K128];

    pub fn label(self) -> &'static str {
        match self {
            Self::Best => "Máxima (VBR)",
            Self::K320 => "320 kbps",
            Self::K256 => "256 kbps",
            Self::K192 => "192 kbps",
            Self::K128 => "128 kbps",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemePref,
    pub output_dir: PathBuf,
    pub audio_format: AudioFormat,
    pub audio_quality: AudioQuality,
    /// Plantilla de nombre de yt-dlp (sin extensión).
    pub filename_template: String,
    pub max_concurrent: u8,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    pub square_cover: bool,
    pub check_app_updates: bool,
    /// Canal de yt-dlp: estable o nightly.
    pub ytdlp_channel: Channel,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemePref::System,
            output_dir: paths::default_output_dir(),
            audio_format: AudioFormat::Mp3,
            audio_quality: AudioQuality::Best,
            filename_template: "%(artist,uploader)s - %(title)s".into(),
            max_concurrent: 3,
            embed_metadata: true,
            embed_thumbnail: true,
            square_cover: true,
            check_app_updates: true,
            ytdlp_channel: Channel::Stable,
        }
    }
}

impl Config {
    /// Carga los ajustes. Si el archivo no existe se usan los de serie; si está dañado se
    /// guarda una copia `.bak` y también se usan los de serie, para que la app siempre arranque.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                tracing::warn!("no se pudo leer {}: {e}", path.display());
                return Self::default();
            }
        };
        // Algunos editores (p. ej. PowerShell 5) guardan UTF-8 con BOM.
        match toml::from_str::<Self>(text.trim_start_matches('\u{feff}')) {
            Ok(mut cfg) => {
                cfg.max_concurrent = cfg.max_concurrent.clamp(1, 5);
                cfg
            }
            Err(e) => {
                tracing::warn!("config.toml no es válido, se usan los ajustes de serie: {e}");
                let _ = std::fs::copy(path, path.with_extension("toml.bak"));
                Self::default()
            }
        }
    }

    /// Escribe en un archivo temporal y lo renombra, para no dejar un config a medias.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).context("no se pudieron serializar los ajustes")?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("no se pudo escribir {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("no se pudo guardar {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let cfg = Config { audio_format: AudioFormat::Flac, max_concurrent: 2, ..Config::default() };
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), cfg);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let cfg: Config = toml::from_str("theme = \"dark\"").unwrap();
        assert_eq!(cfg.theme, ThemePref::Dark);
        assert_eq!(cfg.audio_format, AudioFormat::Mp3);
        assert_eq!(cfg.max_concurrent, 3);
    }

    #[test]
    fn broken_file_falls_back_and_keeps_backup() {
        let dir = std::env::temp_dir().join(format!("youdownload-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "esto no es toml [[[").unwrap();

        assert_eq!(Config::load(&path), Config::default());
        assert!(path.with_extension("toml.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf8_bom_is_accepted() {
        let dir = std::env::temp_dir().join(format!("youdownload-bom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "\u{feff}theme = \"light\"\n").unwrap();
        assert_eq!(Config::load(&path).theme, ThemePref::Light);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_then_load() {
        let dir = std::env::temp_dir().join(format!("youdownload-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let cfg = Config { theme: ThemePref::Light, ..Config::default() };
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path), cfg);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

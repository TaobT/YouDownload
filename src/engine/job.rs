//! Un trabajo de la cola: un vídeo que descargar, o una lista que hay que leer para convertirla
//! en un trabajo por vídeo.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{AudioFormat, AudioQuality, Config};
use crate::links::LinkKind;

pub type JobId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobState {
    Queued,
    /// Leyendo una lista o canal para crear un trabajo por vídeo.
    Expanding,
    Starting,
    Downloading,
    /// Convirtiendo, etiquetando, incrustando la portada…
    Processing,
    Done,
    Failed,
    Canceled,
}

impl JobState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Expanding | Self::Starting | Self::Downloading | Self::Processing)
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Canceled)
    }
}

/// Lo que se sabe del vídeo: del enlace, de la lista o de yt-dlp al empezar la descarga.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub title: Option<String>,
    pub channel: Option<String>,
    pub duration: Option<f64>,
}

/// Opciones congeladas al añadir el trabajo: cambiar los ajustes no altera lo que ya está en cola.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadOptions {
    pub format: AudioFormat,
    pub quality: AudioQuality,
    pub output_dir: PathBuf,
    pub template: String,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    pub square_cover: bool,
}

impl From<&Config> for DownloadOptions {
    fn from(c: &Config) -> Self {
        Self {
            format: c.audio_format,
            quality: c.audio_quality,
            output_dir: c.output_dir.clone(),
            template: c.filename_template.clone(),
            embed_metadata: c.embed_metadata,
            embed_thumbnail: c.embed_thumbnail,
            square_cover: c.square_cover,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
    /// Bytes por segundo.
    pub speed: Option<f64>,
    /// Segundos restantes.
    pub eta: Option<u64>,
    /// Paso de posprocesado en curso (nombre de yt-dlp: `ExtractAudio`, `EmbedThumbnail`…).
    pub stage: Option<String>,
}

impl Progress {
    pub fn fraction(&self) -> Option<f32> {
        self.total.filter(|t| *t > 0).map(|t| (self.downloaded as f64 / t as f64).clamp(0.0, 1.0) as f32)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobError {
    /// Explicación corta para la lista.
    pub summary: String,
    /// Mensaje original de yt-dlp, para el tooltip y el log.
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    pub kind: LinkKind,
    pub url: String,
    /// ID del vídeo de YouTube (vacío en listas y canales).
    pub video_id: String,
    pub meta: Meta,
    /// Lista de la que salió el vídeo, si salió de una.
    #[serde(default)]
    pub playlist: Option<String>,
    pub options: DownloadOptions,
    pub state: JobState,
    #[serde(default)]
    pub output: Option<PathBuf>,
    #[serde(default)]
    pub error: Option<JobError>,
    pub added_at: u64,
    #[serde(default)]
    pub finished_at: Option<u64>,
    #[serde(skip)]
    pub progress: Progress,
}

impl Job {
    pub fn display_title(&self) -> &str {
        self.meta.title.as_deref().unwrap_or(&self.url)
    }
}

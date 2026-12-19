//! Buscar la última versión de una herramienta en GitHub e instalarla verificada.

use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::{Channel, Entry, Manifest, Tool};
use crate::net::{self, Asset};

#[derive(Debug, Clone)]
pub struct Update {
    pub tool: Tool,
    pub version: String,
    pub asset: Asset,
}

fn source(tool: Tool, channel: Channel) -> (&'static str, &'static str) {
    match (tool, channel) {
        (Tool::YtDlp, Channel::Stable) => ("yt-dlp/yt-dlp", "yt-dlp.exe"),
        (Tool::YtDlp, Channel::Nightly) => ("yt-dlp/yt-dlp-nightly-builds", "yt-dlp.exe"),
        (Tool::Deno, _) => ("denoland/deno", "deno-x86_64-pc-windows-msvc.zip"),
        // La build "shared" de yt-dlp: es la que recomienda yt-dlp y pesa la mitad que la estática.
        (Tool::Ffmpeg, _) => ("yt-dlp/FFmpeg-Builds", "ffmpeg-master-latest-win64-gpl-shared.zip"),
    }
}

/// Consulta la última versión publicada (una petición a la API de GitHub).
pub fn find_update(tool: Tool, channel: Channel) -> Result<Update> {
    let (repo, asset_name) = source(tool, channel);
    let release = net::latest_release(repo)?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .cloned()
        .with_context(|| format!("la última versión de {repo} no trae {asset_name}"))?;
    let version = match tool {
        Tool::YtDlp => release.tag_name.clone(),
        Tool::Deno => release.tag_name.trim_start_matches('v').to_string(),
        // FFmpeg-Builds publica a diario bajo la etiqueta "latest": la versión es la fecha.
        Tool::Ffmpeg => asset
            .updated_at
            .as_deref()
            .and_then(|d| d.get(..10))
            .map(|d| d.replace('-', "."))
            .unwrap_or_else(|| release.name.clone().unwrap_or(release.tag_name.clone())),
    };
    Ok(Update { tool, version, asset })
}

/// Descarga, verifica e instala `update` en `dir/<herramienta>/<versión>/`.
/// No toca el manifiesto: devuelve la entrada para que la guarde quien llama.
pub fn install(update: &Update, dir: &Path, progress: impl FnMut(u64, Option<u64>) -> bool) -> Result<Entry> {
    let tool = update.tool;
    let sha = update.asset.sha256()?.to_ascii_lowercase();
    let version_dir = sanitize(&update.version);
    let rel_dir = format!("{}/{version_dir}", tool.dir_name());
    let target = dir.join(&rel_dir);
    if target.exists() {
        std::fs::remove_dir_all(&target).with_context(|| format!("no se pudo limpiar {}", target.display()))?;
    }
    std::fs::create_dir_all(&target)?;

    let result = (|| -> Result<()> {
        match tool {
            Tool::YtDlp => net::download_verified(&update.asset.browser_download_url, &target.join(tool.exe_name()), &sha, progress),
            Tool::Deno | Tool::Ffmpeg => {
                let downloads = dir.join(".downloads");
                std::fs::create_dir_all(&downloads)?;
                let zip_path = downloads.join(&update.asset.name);
                net::download_verified(&update.asset.browser_download_url, &zip_path, &sha, progress)?;
                let extracted = if tool == Tool::Deno {
                    extract(&zip_path, &target, |name| name == "deno.exe")
                } else {
                    // Solo bin\: ffmpeg.exe, ffprobe.exe y sus DLL. ffplay (25 MB) no hace falta.
                    extract(&zip_path, &target, |name| {
                        let mut parts = name.rsplit('/');
                        let file = parts.next().unwrap_or_default();
                        parts.next() == Some("bin") && !file.eq_ignore_ascii_case("ffplay.exe")
                    })
                };
                let _ = std::fs::remove_file(&zip_path);
                extracted
            }
        }
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&target);
        return Err(e);
    }

    let exe = target.join(tool.exe_name());
    if !exe.is_file() {
        bail!("tras instalar {} no aparece {}", tool.label(), tool.exe_name());
    }
    if tool == Tool::Ffmpeg && !target.join("ffprobe.exe").is_file() {
        bail!("el paquete de ffmpeg no trae ffprobe.exe");
    }
    Ok(Entry {
        version: update.version.clone(),
        path: format!("{rel_dir}/{}", tool.exe_name()),
        sha256: net::sha256_file(&exe)?,
        previous: None,
    })
}

/// Extrae a `target` (sin subcarpetas) los archivos del zip cuyo nombre cumpla `keep`.
fn extract(zip_path: &Path, target: &Path, keep: impl Fn(&str) -> bool) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(zip_path)?).context("el zip descargado no es válido")?;
    let mut count = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if !entry.is_file() || !keep(entry.name()) {
            continue;
        }
        let Some(file_name) = entry.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_owned())) else {
            continue;
        };
        let mut out = File::create(target.join(&file_name))?;
        std::io::copy(&mut entry, &mut out).context("no se pudo extraer el zip")?;
        count += 1;
    }
    if count == 0 {
        bail!("el zip no contiene los archivos esperados");
    }
    Ok(())
}

/// Borra las versiones que ya no usa el manifiesto (ni la actual ni la anterior).
/// Los errores se ignoran: si un ejecutable sigue abierto, se borrará en otro arranque.
pub fn cleanup(dir: &Path, manifest: &Manifest) {
    let _ = std::fs::remove_dir_all(dir.join(".downloads"));
    for tool in Tool::ALL {
        let Ok(versions) = std::fs::read_dir(dir.join(tool.dir_name())) else { continue };
        let keep: Vec<String> = manifest
            .tools
            .get(&tool)
            .into_iter()
            .flat_map(|e| std::iter::once(e).chain(e.previous.as_deref()))
            .map(|e| e.path.clone())
            .collect();
        for version in versions.flatten() {
            let rel = format!("{}/{}/", tool.dir_name(), version.file_name().to_string_lossy());
            if !keep.iter().any(|k| k.starts_with(&rel)) {
                if let Err(e) = std::fs::remove_dir_all(version.path()) {
                    tracing::debug!("no se pudo borrar {}: {e}", version.path().display());
                }
            }
        }
    }
}

fn sanitize(version: &str) -> String {
    version
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_versions() {
        assert_eq!(sanitize("2026.12.18.232715"), "2026.12.18.232715");
        assert_eq!(sanitize("Latest (2026/12)"), "Latest__2026_12_");
    }

    #[test]
    fn cleanup_keeps_current_and_previous() {
        let dir = std::env::temp_dir().join(format!("youdownload-cleanup-{}", std::process::id()));
        for v in ["1", "2", "3"] {
            std::fs::create_dir_all(dir.join(format!("yt-dlp/{v}"))).unwrap();
        }
        let entry = |v: &str| Entry { version: v.into(), path: format!("yt-dlp/{v}/yt-dlp.exe"), sha256: String::new(), previous: None };
        let mut m = Manifest::default();
        m.tools.insert(Tool::YtDlp, Entry { previous: Some(Box::new(entry("2"))), ..entry("3") });
        cleanup(&dir, &m);
        assert!(!dir.join("yt-dlp/1").exists());
        assert!(dir.join("yt-dlp/2").exists());
        assert!(dir.join("yt-dlp/3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

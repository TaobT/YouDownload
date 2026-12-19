//! HTTP: consultas a la API de GitHub y descargas verificadas con SHA-256.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

pub const USER_AGENT: &str = concat!("YouDownload/", env!("CARGO_PKG_VERSION"));

pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .new_agent()
    })
}

pub fn get_json<T: DeserializeOwned>(url: &str) -> Result<T> {
    let mut resp = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .with_context(|| format!("no se pudo consultar {url}"))?;
    resp.body_mut().read_json().with_context(|| format!("respuesta no válida de {url}"))
}

pub fn get_bytes(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut resp = agent().get(url).call().with_context(|| format!("no se pudo descargar {url}"))?;
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .with_context(|| format!("no se pudo leer {url}"))
}

/// Descarga `url` en `dest` comprobando que el SHA-256 coincide con `sha256_hex`.
/// Escribe primero en `<dest>.part`, así un corte nunca deja un archivo a medias con el nombre bueno.
/// `progress(descargado, total)` se llama a menudo; si devuelve `false`, se cancela.
pub fn download_verified(
    url: &str,
    dest: &Path,
    sha256_hex: &str,
    mut progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<()> {
    let mut resp = agent().get(url).call().with_context(|| format!("no se pudo descargar {url}"))?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());

    let part = dest.with_extension("part");
    let result = (|| {
        let mut file = BufWriter::new(File::create(&part).with_context(|| format!("no se pudo crear {}", part.display()))?);
        let mut reader = resp.body_mut().as_reader();
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).context("la descarga se cortó")?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).context("no se pudo escribir en disco")?;
            done += n as u64;
            if !progress(done, total) {
                bail!("descarga cancelada");
            }
        }
        file.flush()?;
        let got = hex(&hasher.finalize());
        if !got.eq_ignore_ascii_case(sha256_hex) {
            bail!("la suma SHA-256 no coincide (esperada {sha256_hex}, obtenida {got})");
        }
        Ok(())
    })();

    match result {
        Ok(()) => {
            std::fs::rename(&part, dest).with_context(|| format!("no se pudo guardar {}", dest.display()))?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("no se pudo abrir {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

// ---------------------------------------------------------------- GitHub Releases

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub html_url: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    /// `sha256:<hex>`; GitHub lo calcula para cada archivo publicado.
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl Asset {
    pub fn sha256(&self) -> Result<&str> {
        self.digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .with_context(|| format!("GitHub no da la suma SHA-256 de {}", self.name))
    }
}

pub fn latest_release(repo: &str) -> Result<Release> {
    get_json(&format!("https://api.github.com/repos/{repo}/releases/latest"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x00, 0xab, 0xff]), "00abff");
    }

    #[test]
    fn asset_digest() {
        let a: Asset = serde_json::from_str(
            r#"{"name":"x.zip","size":1,"browser_download_url":"u","digest":"sha256:ABCD"}"#,
        )
        .unwrap();
        assert_eq!(a.sha256().unwrap(), "ABCD");
        let b: Asset = serde_json::from_str(r#"{"name":"x.zip","size":1,"browser_download_url":"u"}"#).unwrap();
        assert!(b.sha256().is_err());
    }
}

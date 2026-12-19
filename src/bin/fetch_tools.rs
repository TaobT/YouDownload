//! Descarga y verifica yt-dlp, Deno y ffmpeg en una carpeta, con su `tools.json`.
//!
//! Uso: `cargo run --release --bin fetch-tools -- [carpeta]` (por defecto `vendor/tools`).
//! Si una herramienta ya está en su última versión, no se vuelve a descargar.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use youdownload::tools::{Channel, Manifest, Tool, cleanup, find_update, install};

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("vendor/tools"));
    std::fs::create_dir_all(&dir)?;
    let mut manifest = Manifest::load(&dir);

    for tool in Tool::ALL {
        let update = find_update(tool, Channel::Stable)?;
        if let Some(entry) = manifest.tools.get(&tool)
            && entry.version == update.version
            && entry.exe(&dir).is_file()
        {
            println!("{} {} ya está.", tool.label(), update.version);
            continue;
        }
        let size_mb = update.asset.size as f64 / 1_000_000.0;
        print!("{} {} ({size_mb:.1} MB): ", tool.label(), update.version);
        let mut shown = 0;
        let entry = install(&update, &dir, |done, total| {
            let pct = total.map_or(0, |t| done * 100 / t.max(1));
            if pct >= shown + 10 {
                shown = pct - pct % 10;
                print!("{shown}% ");
                let _ = std::io::stdout().flush();
            }
            true
        })?;
        println!("verificado.");
        manifest.tools.insert(tool, entry);
        manifest.save(&dir)?;
    }

    cleanup(&dir, &manifest);
    println!("Herramientas listas en {}", dir.display());
    Ok(())
}

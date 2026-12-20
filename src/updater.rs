//! Actualizaciones de la propia app con Velopack: busca versiones nuevas en GitHub Releases, las
//! descarga en segundo plano y las instala al pulsar «Reiniciar» o al cerrar la app.
//!
//! Solo funciona en la app instalada; en desarrollo `UpdateManager` no encuentra la instalación y
//! el actualizador queda desactivado.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use velopack::sources::{AutoSource, GithubSource, UpdateSource};
use velopack::{UpdateCheck, UpdateManager, VelopackAsset};

/// Dónde se publican las versiones. Al compilar se puede cambiar con la variable de entorno
/// `YOUDOWNLOAD_UPDATE_SOURCE`, y al ejecutar también (sirve para probar con una carpeta local).
const DEFAULT_SOURCE: &str = "https://github.com/TaobT/YouDownload";
/// Mientras la app está abierta se vuelve a mirar de vez en cuando.
const RECHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Versión a la que se acaba de actualizar (la rellena el hook de Velopack al arrancar).
pub static UPDATED_TO: OnceLock<String> = OnceLock::new();

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// No es una instalación de Velopack (desarrollo): no hay actualizaciones.
    Unavailable,
    Idle,
    Checking,
    UpToDate,
    Downloading { version: String, percent: i16 },
    /// Descargada: se instala al reiniciar o al cerrar.
    Ready { version: String },
    /// Solo se muestra si la comprobación la pidió el usuario.
    Failed(String),
}

struct Inner {
    manager: Option<UpdateManager>,
    status: Mutex<Status>,
    pending: Mutex<Option<VelopackAsset>>,
    running: AtomicBool,
    repaint: Mutex<Option<egui::Context>>,
}

#[derive(Clone)]
pub struct Updater {
    inner: Arc<Inner>,
}

impl Updater {
    pub fn new() -> Self {
        let source_url = source_url();
        let source: Box<dyn UpdateSource> = if source_url.starts_with("https://github.com/") {
            Box::new(GithubSource::new(&source_url, None, false))
        } else {
            Box::new(AutoSource::new(&source_url))
        };
        let manager = match UpdateManager::new_boxed(source, None, None) {
            Ok(manager) => {
                tracing::info!(source = %source_url, version = %manager.get_current_version_as_string(), "actualizador listo");
                Some(manager)
            }
            Err(e) => {
                tracing::info!("sin actualizaciones automáticas (no es una instalación): {e}");
                None
            }
        };
        let pending = manager.as_ref().and_then(|m| m.get_update_pending_restart());
        let status = match (&manager, &pending) {
            (None, _) => Status::Unavailable,
            (Some(_), Some(asset)) => Status::Ready { version: asset.Version.clone() },
            (Some(_), None) => Status::Idle,
        };
        Self {
            inner: Arc::new(Inner {
                manager,
                status: Mutex::new(status),
                pending: Mutex::new(pending),
                running: AtomicBool::new(false),
                repaint: Mutex::new(None),
            }),
        }
    }

    /// Para que la ventana se repinte cuando cambie el estado.
    pub fn attach(&self, ctx: egui::Context) {
        *self.inner.repaint.lock().unwrap() = Some(ctx);
    }

    pub fn status(&self) -> Status {
        self.inner.status.lock().unwrap().clone()
    }

    pub fn is_available(&self) -> bool {
        self.inner.manager.is_some()
    }

    /// Comprueba ahora y luego cada pocas horas, en segundo plano.
    pub fn start_background_checks(&self) {
        if !self.is_available() {
            return;
        }
        let this = self.clone();
        let _ = std::thread::Builder::new().name("app-update".into()).spawn(move || {
            loop {
                this.check_blocking(false);
                std::thread::sleep(RECHECK_EVERY);
            }
        });
    }

    /// Comprobación pedida por el usuario: si falla, se le enseña el error.
    pub fn check_now(&self) {
        if !self.is_available() {
            return;
        }
        let this = self.clone();
        let _ = std::thread::Builder::new().name("app-update-now".into()).spawn(move || this.check_blocking(true));
    }

    fn check_blocking(&self, manual: bool) {
        let Some(manager) = &self.inner.manager else { return };
        if matches!(self.status(), Status::Ready { .. }) || self.inner.running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.set(Status::Checking);
        let status = match manager.check_for_updates() {
            Ok(UpdateCheck::UpdateAvailable(info)) => {
                let version = info.TargetFullRelease.Version.clone();
                tracing::info!(%version, "hay una versión nueva; descargando");
                self.set(Status::Downloading { version: version.clone(), percent: 0 });
                let (tx, rx) = std::sync::mpsc::channel::<i16>();
                let this = self.clone();
                let progress_version = version.clone();
                let forward = std::thread::spawn(move || {
                    for percent in rx {
                        this.set(Status::Downloading { version: progress_version.clone(), percent });
                    }
                });
                let result = manager.download_updates(&info, Some(tx));
                let _ = forward.join();
                match result {
                    Ok(()) => {
                        tracing::info!(%version, "actualización descargada");
                        *self.inner.pending.lock().unwrap() = Some(info.TargetFullRelease.clone());
                        Status::Ready { version }
                    }
                    Err(e) => self.failure(manual, format!("no se pudo descargar la actualización: {e}")),
                }
            }
            Ok(UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty) => {
                tracing::info!("YouDownload está al día");
                Status::UpToDate
            }
            Err(e) => self.failure(manual, format!("no se pudo buscar actualizaciones: {e}")),
        };
        self.set(status);
        self.inner.running.store(false, Ordering::SeqCst);
    }

    fn failure(&self, manual: bool, message: String) -> Status {
        tracing::warn!("{message}");
        if manual { Status::Failed(message) } else { Status::Idle }
    }

    fn set(&self, status: Status) {
        *self.inner.status.lock().unwrap() = status;
        if let Some(ctx) = &*self.inner.repaint.lock().unwrap() {
            ctx.request_repaint();
        }
    }

    /// Instala la versión descargada y vuelve a abrir la app. Si va bien, no vuelve.
    pub fn restart_now(&self) {
        let (Some(manager), Some(asset)) = (&self.inner.manager, self.inner.pending.lock().unwrap().clone()) else {
            return;
        };
        tracing::info!(version = %asset.Version, "reiniciando para actualizar");
        if let Err(e) = manager.apply_updates_and_restart(&asset) {
            tracing::error!("no se pudo aplicar la actualización: {e}");
            self.set(Status::Failed(format!("no se pudo instalar la actualización: {e}")));
        }
    }

    /// Al cerrar la app: si hay una versión descargada, se instala en silencio al salir.
    pub fn apply_on_exit(&self) {
        let (Some(manager), Some(asset)) = (&self.inner.manager, self.inner.pending.lock().unwrap().clone()) else {
            return;
        };
        tracing::info!(version = %asset.Version, "se instalará la actualización al salir");
        if let Err(e) = manager.wait_exit_then_apply_updates(&asset, true, false, Vec::<String>::new()) {
            tracing::error!("no se pudo programar la actualización: {e}");
        }
    }
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

fn source_url() -> String {
    std::env::var("YOUDOWNLOAD_UPDATE_SOURCE")
        .ok()
        .or_else(|| option_env!("YOUDOWNLOAD_UPDATE_SOURCE").map(str::to_string))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SOURCE.to_string())
}

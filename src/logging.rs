//! Logs en archivo con rotación diaria (se guardan los 7 últimos días).

use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::writer::MakeWriterExt;

const DEFAULT_FILTER: &str =
    "info,wgpu_core=warn,wgpu_hal=warn,wgpu_hal::gles=error,naga=warn,eframe=warn,egui_wgpu=warn";

/// Inicia los logs. Hay que conservar el guard mientras viva la app: al soltarlo se vacía el búfer.
pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_env("YOUDOWNLOAD_LOG").unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));

    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("youdownload")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs_dir);

    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false);

    let guard = match appender {
        Ok(appender) => {
            let (file, guard) = tracing_appender::non_blocking(appender);
            // En debug también se ve en la consola.
            if cfg!(debug_assertions) {
                builder.with_writer(file.and(std::io::stderr)).init();
            } else {
                builder.with_writer(file).init();
            }
            Some(guard)
        }
        Err(e) => {
            builder.with_writer(std::io::stderr).init();
            tracing::warn!("no se pudo abrir el archivo de log: {e}");
            None
        }
    };

    install_panic_hook();
    guard
}

/// Los pánicos van al log además de a stderr (en release no hay consola).
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("pánico: {info}");
        default(info);
    }));
}

// En release no se abre ventana de consola.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod gpu;
mod links;
mod logging;
mod paths;
mod theme;

fn main() {
    // Velopack tiene que ir lo primero: atiende los hooks de instalación y actualización,
    // y puede cerrar o reiniciar el proceso para aplicar una actualización pendiente.
    velopack::VelopackApp::build().run();

    let paths = match paths::AppPaths::resolve() {
        Ok(paths) => paths,
        Err(e) => return fatal(&format!("No se pudieron preparar las carpetas de datos:\n{e:#}")),
    };
    let _log_guard = logging::init(&paths.logs_dir());
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        kind = ?paths.kind,
        data = %paths.data_dir.display(),
        local = %paths.local_dir.display(),
        "YouDownload arrancando"
    );

    let config = config::Config::load(&paths.config_file());

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("YouDownload")
        .with_app_id("YouDownload")
        .with_inner_size([920.0, 640.0])
        .with_min_inner_size([640.0, 460.0]);
    match eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => tracing::warn!("icono no válido: {e}"),
    }

    let options = eframe::NativeOptions { viewport, wgpu_options: gpu::wgpu_options(), ..Default::default() };
    let result = eframe::run_native(
        "YouDownload",
        options,
        Box::new(|cc| Ok(Box::new(app::YouDownloadApp::new(cc, paths, config)))),
    );
    if let Err(e) = result {
        tracing::error!("no se pudo abrir la ventana: {e}");
        fatal(&format!("No se pudo abrir la ventana:\n{e}"));
    }
    tracing::info!("YouDownload cerrado");
}

/// Error sin interfaz disponible: se avisa con un cuadro de diálogo nativo.
fn fatal(message: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("YouDownload")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

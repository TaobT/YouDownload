//! Ventana principal: barra para añadir enlaces, la cola y los completados.

use std::time::Duration;

use egui::{Align, Color32, Layout, RichText, ScrollArea, Sense, UiBuilder, vec2};

use crate::config::{AudioFormat, AudioQuality, Config, ThemePref};
use crate::engine::{DownloadOptions, Engine, Job, JobId, JobState};
use crate::links::{self, LinkKind};
use crate::paths::{AppPaths, InstallKind};
use crate::platform;
use crate::theme;
use crate::tools::{Activity, Origin, Tool, ToolManager, ToolsState};
use crate::updater::{self, Status as UpdateStatus, Updater};

/// Alto fijo de cada fila de la lista: permite pintar solo las filas visibles.
const ROW_H: f32 = 64.0;

/// Lo que se pulsa en una fila; se aplica después de pintar la lista.
enum Action {
    Cancel(JobId),
    Retry(JobId),
    Remove(JobId),
    RetryFailed,
    CancelAll,
    Clear(&'static [JobState]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Queue,
    Done,
}

struct Notice {
    text: String,
    warning: bool,
}

pub struct YouDownloadApp {
    paths: AppPaths,
    config: Config,
    tools: ToolManager,
    engine: Engine,
    updater: Updater,
    input: String,
    tab: Tab,
    notice: Option<Notice>,
}

impl YouDownloadApp {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: AppPaths, config: Config, updater: Updater) -> Self {
        theme::install(&cc.egui_ctx, config.theme);
        let ctx = cc.egui_ctx.clone();
        // El progreso llega muchas veces por segundo: basta con repintar cada ~100 ms.
        let tools = ToolManager::new(paths.tool_dirs(), move || ctx.request_repaint_after(Duration::from_millis(100)));
        tools.check(config.ytdlp_channel, false);
        let ctx = cc.egui_ctx.clone();
        let engine = Engine::new(paths.queue_file(), paths.temp_dir(), tools.clone(), config.max_concurrent, move |after| {
            ctx.request_repaint_after(after)
        });
        updater.attach(cc.egui_ctx.clone());
        if config.check_app_updates {
            updater.start_background_checks();
        }
        let notice = updater::UPDATED_TO
            .get()
            .map(|v| Notice { text: format!("YouDownload se ha actualizado a la versión {v}."), warning: false });
        Self { paths, config, tools, engine, updater, input: String::new(), tab: Tab::Queue, notice }
    }

    /// Añade a la cola los enlaces que haya en `text` y deja un aviso con el resultado.
    fn add_links(&mut self, text: &str) {
        let found = links::extract(text);
        if found.is_empty() {
            self.notice = Some(Notice { text: "No se encontró ningún enlace de YouTube.".into(), warning: true });
            return;
        }
        let result = self.engine.add(&found, &DownloadOptions::from(&self.config));
        let added = match result.added {
            1 => "Añadido 1 enlace".to_string(),
            n => format!("Añadidos {n} enlaces"),
        };
        self.notice = Some(match (result.added, result.duplicates) {
            (0, _) => Notice { text: "Esos enlaces ya estaban en la cola.".into(), warning: true },
            (_, 0) => Notice { text: format!("{added}."), warning: false },
            (_, d) => Notice { text: format!("{added}; {d} ya estaban en la cola."), warning: false },
        });
        self.tab = Tab::Queue;
        tracing::info!(added = result.added, duplicates = result.duplicates, "enlaces añadidos a la cola");
    }

    fn save_config(&self) {
        if let Err(e) = self.config.save(&self.paths.config_file()) {
            tracing::error!("{e:#}");
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("YouDownload").heading().strong().color(theme::accent(ui.ctx())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let icon = match self.config.theme {
                    ThemePref::System => "💻",
                    ThemePref::Light => "☀",
                    ThemePref::Dark => "🌙",
                };
                let next = self.config.theme.next();
                if ui
                    .button(icon)
                    .on_hover_text(format!("{} (clic: {})", self.config.theme.label(), next.label().to_lowercase()))
                    .clicked()
                {
                    self.config.theme = next;
                    theme::apply(ui.ctx(), next);
                }
            });
        });
    }

    fn add_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let button_w = 90.0;
            let edit = egui::TextEdit::multiline(&mut self.input)
                .hint_text("Pega aquí uno o varios enlaces de YouTube (Ctrl+V)")
                .desired_rows(2)
                .desired_width(ui.available_width() - button_w - ui.spacing().item_spacing.x);
            let response = ui.add(edit);
            let submit = response.has_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl);
            let clicked = ui
                .add_enabled(!self.input.trim().is_empty(), egui::Button::new("Añadir").min_size([button_w, 0.0].into()))
                .on_hover_text("Ctrl+Enter")
                .clicked();
            if (clicked || submit) && !self.input.trim().is_empty() {
                let text = std::mem::take(&mut self.input);
                self.add_links(&text);
            }
        });

        ui.horizontal(|ui| {
            ui.label("Formato");
            egui::ComboBox::from_id_salt("format")
                .selected_text(self.config.audio_format.label())
                .width(190.0)
                .show_ui(ui, |ui| {
                    for f in AudioFormat::ALL {
                        ui.selectable_value(&mut self.config.audio_format, f, f.label());
                    }
                });

            ui.add_space(8.0);
            ui.add_enabled_ui(self.config.audio_format.has_quality(), |ui| {
                ui.label("Calidad");
                egui::ComboBox::from_id_salt("quality")
                    .selected_text(self.config.audio_quality.label())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for q in AudioQuality::ALL {
                            ui.selectable_value(&mut self.config.audio_quality, q, q.label());
                        }
                    });
            })
            .response
            .on_disabled_hover_text("Este formato no se recodifica: se guarda sin pérdida o tal cual lo da YouTube");

            ui.add_space(8.0);
            ui.label("A la vez");
            let before = self.config.max_concurrent;
            egui::ComboBox::from_id_salt("concurrent")
                .selected_text(self.config.max_concurrent.to_string())
                .width(44.0)
                .show_ui(ui, |ui| {
                    for n in 1..=5u8 {
                        ui.selectable_value(&mut self.config.max_concurrent, n, n.to_string());
                    }
                })
                .response
                .on_hover_text("Descargas simultáneas");
            if self.config.max_concurrent != before {
                self.engine.set_max_concurrent(self.config.max_concurrent);
            }
        });

        ui.horizontal(|ui| {
            ui.label("Carpeta");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Abrir").clicked() {
                    let _ = std::fs::create_dir_all(&self.config.output_dir);
                    platform::open(&self.config.output_dir);
                }
                if ui.button("Cambiar…").clicked() {
                    if let Some(dir) = rfd::FileDialog::new().set_directory(&self.config.output_dir).pick_folder() {
                        self.config.output_dir = dir;
                    }
                }
                ui.add(
                    egui::Label::new(RichText::new(self.config.output_dir.display().to_string()).monospace())
                        .truncate(),
                );
            });
        });
    }

    fn tabs(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let (queued, done, failed, pending, cleanable) = self.engine.read(|jobs| {
            let count = |f: &dyn Fn(&Job) -> bool| jobs.iter().filter(|j| f(j)).count();
            (
                count(&|j| j.state != JobState::Done),
                count(&|j| j.state == JobState::Done),
                count(&|j| j.state == JobState::Failed),
                count(&|j| !j.state.is_finished()),
                count(&|j| matches!(j.state, JobState::Failed | JobState::Canceled)),
            )
        });
        let mut actions = Vec::new();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Queue, format!("Cola ({queued})"));
            ui.selectable_value(&mut self.tab, Tab::Done, format!("Completados ({done})"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match self.tab {
                    Tab::Queue => {
                        if cleanable > 0 && ui.small_button("Limpiar").on_hover_text("Quitar los fallidos y cancelados").clicked() {
                            actions.push(Action::Clear(&[JobState::Failed, JobState::Canceled]));
                        }
                        if failed > 0 && ui.small_button(format!("Reintentar fallidos ({failed})")).clicked() {
                            actions.push(Action::RetryFailed);
                        }
                        if pending > 1 && ui.small_button("Cancelar todo").clicked() {
                            actions.push(Action::CancelAll);
                        }
                    }
                    Tab::Done if done > 0 => {
                        let clear = ui.small_button("Limpiar lista").on_hover_text("Los archivos no se borran");
                        if clear.clicked() {
                            actions.push(Action::Clear(&[JobState::Done]));
                        }
                    }
                    _ => {}
                }
                if let Some(notice) = &self.notice {
                    let color = if notice.warning { ui.visuals().warn_fg_color } else { ui.visuals().weak_text_color() };
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(&notice.text).color(color)).truncate())
                            .on_hover_text(&notice.text);
                    });
                }
            });
        });
        actions
    }

    fn job_list(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let tools_ready = self.engine.tools_ready();
        let tab = self.tab;
        self.engine.read(|jobs| {
            let visible: Vec<&Job> = match tab {
                Tab::Queue => jobs.iter().filter(|j| j.state != JobState::Done).collect(),
                Tab::Done => {
                    let mut done: Vec<&Job> = jobs.iter().filter(|j| j.state == JobState::Done).collect();
                    done.sort_by_key(|j| std::cmp::Reverse((j.finished_at, j.id)));
                    done
                }
            };
            if visible.is_empty() {
                let text = match tab {
                    Tab::Queue => "Pega un enlace de YouTube para empezar.",
                    Tab::Done => "Aquí aparecerán las descargas terminadas.",
                };
                return empty_state(ui, text);
            }
            ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, visible.len(), |ui, range| {
                for job in &visible[range] {
                    job_row(ui, job, tools_ready, actions);
                }
            });
        });
    }

    fn apply(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Cancel(id) => self.engine.cancel(id),
                Action::Retry(id) => self.engine.retry(id),
                Action::Remove(id) => self.engine.remove(id),
                Action::RetryFailed => self.engine.retry_failed(),
                Action::CancelAll => self.engine.cancel_all(),
                Action::Clear(states) => self.engine.clear(states),
            }
        }
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        let state = self.tools.state();
        ui.horizontal(|ui| {
            let weak = ui.visuals().weak_text_color();
            for tool in Tool::ALL {
                let error = state.errors.get(&tool);
                let (text, color) = match (state.activity.get(&tool), state.resolved.get(&tool)) {
                    (Some(Activity::Checking), _) => (format!("{}: comprobando…", tool.label()), weak),
                    (Some(Activity::Downloading { done, total }), _) => {
                        let progress = match total {
                            Some(t) if *t > 0 => format!("{}%", done * 100 / t),
                            _ => format!("{:.1} MB", *done as f64 / 1e6),
                        };
                        (format!("{}: descargando {progress}", tool.label()), theme::accent(ui.ctx()))
                    }
                    (None, Some(r)) => {
                        let version = r.version.as_deref().unwrap_or("del sistema");
                        let color = if error.is_some() { ui.visuals().warn_fg_color } else { weak };
                        (format!("{} {version}", tool.label()), color)
                    }
                    (None, None) => (format!("{}: falta", tool.label()), ui.visuals().error_fg_color),
                };
                let mut hover = match state.resolved.get(&tool) {
                    Some(r) => {
                        let origin = match r.origin {
                            Origin::Bundled => "incluida en la app",
                            Origin::Updated => "descargada por la app",
                            Origin::System => "del sistema (PATH)",
                        };
                        format!("{origin}\n{}", r.exe.display())
                    }
                    None => "No está instalada. Se descargará automáticamente.".to_string(),
                };
                if let Some(e) = error {
                    hover.push_str(&format!("\n\nÚltimo error: {e}"));
                }
                ui.label(RichText::new(text).small().color(color)).on_hover_text(hover);
            }

            let button = egui::Button::new(RichText::new("Comprobar").small());
            if ui
                .add_enabled(!state.busy, button)
                .on_hover_text("Buscar versiones nuevas de yt-dlp, Deno y ffmpeg")
                .clicked()
            {
                self.tools.check(self.config.ytdlp_channel, true);
            }
            if let Some(message) = &state.message {
                ui.label(RichText::new(message).small().color(weak));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let kind = match self.paths.kind {
                    InstallKind::Installed => "",
                    InstallKind::Portable => " · portable",
                    InstallKind::Dev => " · desarrollo",
                };
                let version = format!("v{}{kind}", env!("CARGO_PKG_VERSION"));
                let data = format!("Datos: {}", self.paths.data_dir.display());
                if self.updater.is_available() {
                    let response = ui
                        .add(egui::Label::new(RichText::new(version).small().color(weak)).sense(Sense::click()))
                        .on_hover_text(format!("Clic: buscar actualizaciones de YouDownload\n{data}"));
                    if response.clicked() {
                        self.updater.check_now();
                    }
                } else {
                    ui.label(RichText::new(version).small().color(weak)).on_hover_text(data);
                }
                let (text, color, hover) = match self.updater.status() {
                    UpdateStatus::Checking => ("Buscando actualización…".to_string(), weak, None),
                    UpdateStatus::Downloading { version, percent } => {
                        (format!("Descargando la versión {version}: {percent}%"), theme::accent(ui.ctx()), None)
                    }
                    UpdateStatus::UpToDate => ("Al día".to_string(), weak, None),
                    UpdateStatus::Failed(e) => {
                        ("No se pudo actualizar".to_string(), ui.visuals().warn_fg_color, Some(e))
                    }
                    _ => (String::new(), weak, None),
                };
                if !text.is_empty() {
                    let label = ui.label(RichText::new(text).small().color(color));
                    if let Some(hover) = hover {
                        label.on_hover_text(hover);
                    }
                }
            });
        });
    }

    /// Primer arranque (o herramientas borradas): la app descarga yt-dlp, ffmpeg y Deno.
    fn tools_banner(&mut self, ui: &mut egui::Ui, state: &ToolsState) {
        let missing: Vec<&str> = state.missing().into_iter().map(Tool::label).collect();
        ui.horizontal(|ui| {
            if state.busy {
                ui.label(RichText::new("Preparando YouDownload (solo la primera vez)").strong());
                let current = state.activity.iter().find_map(|(tool, activity)| match activity {
                    Activity::Downloading { done, total } => Some((*tool, *done, *total)),
                    Activity::Checking => None,
                });
                let (fraction, text) = match current {
                    Some((tool, done, Some(total))) if total > 0 => (
                        done as f32 / total as f32,
                        format!("Descargando {} · {} de {}", tool.label(), human_bytes(done), human_bytes(total)),
                    ),
                    Some((tool, done, _)) => (0.0, format!("Descargando {} · {}", tool.label(), human_bytes(done))),
                    None => (0.0, "Buscando las herramientas…".to_string()),
                };
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(300.0)
                        .desired_height(16.0)
                        .fill(theme::accent(ui.ctx()).gamma_multiply(0.85))
                        .text(RichText::new(text).small().color(Color32::WHITE)),
                );
                ui.label(RichText::new("Puedes ir añadiendo enlaces: empezarán solos.").small().weak())
                    .on_hover_text(format!("Faltan: {}", missing.join(", ")));
            } else {
                ui.label(
                    RichText::new(format!("No se pudieron descargar: {}", missing.join(", ")))
                        .strong()
                        .color(ui.visuals().warn_fg_color),
                );
                let detail = state.errors.values().cloned().collect::<Vec<_>>().join("\n");
                ui.label(RichText::new("Revisa tu conexión a internet y reinténtalo.").small().weak())
                    .on_hover_text(if detail.is_empty() { "Sin detalles".to_string() } else { detail });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Reintentar").clicked() {
                        self.tools.check(self.config.ytdlp_channel, true);
                    }
                });
            }
        });
    }

    fn update_banner(&mut self, ui: &mut egui::Ui, version: &str) {
        let active = self.engine.read(|jobs| jobs.iter().filter(|j| j.state.is_active()).count());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("La versión {version} de YouDownload está lista.")).strong());
            ui.label(RichText::new("Si no reinicias ahora, se instalará al cerrar la app.").small().weak());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut button = ui.button("Reiniciar ahora");
                if active > 0 {
                    button = button.on_hover_text(format!(
                        "Hay {active} descargas en curso: se cortarán y seguirán solas al volver a abrir."
                    ));
                }
                if button.clicked() {
                    self.updater.restart_now();
                }
            });
        });
    }

    /// Ctrl+V fuera de un campo de texto añade los enlaces directamente.
    fn handle_global_paste(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let pasted: Vec<String> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
                .collect()
        });
        for text in pasted {
            self.add_links(&text);
        }
    }
}

impl eframe::App for YouDownloadApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let before = self.config.clone();
        self.handle_global_paste(ui.ctx());
        // Si las herramientas acaban de llegar, arranca lo que estuviera esperando.
        self.engine.pump();
        if let Some(text) = self.engine.take_notices().pop() {
            self.notice = Some(Notice { text, warning: false });
        }

        let margin = egui::Margin::symmetric(14, 8);
        egui::Panel::top("header")
            .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(margin))
            .show(ui, |ui| self.header(ui));
        let tools_state = self.tools.state();
        if !tools_state.missing().is_empty() {
            egui::Panel::top("tools-setup")
                .frame(
                    egui::Frame::side_top_panel(ui.style())
                        .fill(theme::accent(ui.ctx()).gamma_multiply(0.16))
                        .inner_margin(egui::Margin::symmetric(14, 6)),
                )
                .show(ui, |ui| self.tools_banner(ui, &tools_state));
        }
        if let UpdateStatus::Ready { version } = self.updater.status() {
            egui::Panel::top("update")
                .frame(
                    egui::Frame::side_top_panel(ui.style())
                        .fill(theme::accent(ui.ctx()).gamma_multiply(0.16))
                        .inner_margin(egui::Margin::symmetric(14, 6)),
                )
                .show(ui, |ui| self.update_banner(ui, &version));
        }
        egui::Panel::bottom("status")
            .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(14, 4)))
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin::symmetric(14, 12)))
            .show(ui, |ui| {
                self.add_bar(ui);
                ui.separator();
                let mut actions = self.tabs(ui);
                ui.add_space(4.0);
                self.job_list(ui, &mut actions);
                self.apply(actions);
            });

        if self.config != before {
            self.save_config();
        }
    }
}

fn kind_badge(ui: &mut egui::Ui, kind: LinkKind) {
    let accent = theme::accent(ui.ctx());
    egui::Frame::new()
        .fill(accent.gamma_multiply(0.18))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(RichText::new(kind.label()).small().color(accent)));
}

fn job_row(ui: &mut egui::Ui, job: &Job, tools_ready: bool, actions: &mut Vec<Action>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    ui.painter().rect_filled(rect, 8, ui.visuals().faint_bg_color);
    let mut ui = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(12.0, 6.0))).layout(Layout::top_down(Align::Min)));
    let ui = &mut ui;
    let weak = ui.visuals().weak_text_color();

    // Línea 1: título y botones.
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            row_buttons(ui, job, actions);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if job.kind != LinkKind::Video {
                    kind_badge(ui, job.kind);
                }
                ui.add(egui::Label::new(RichText::new(job.display_title()).strong()).truncate())
                    .on_hover_text(&job.url);
            });
        });
    });

    // Línea 2: canal, duración, formato y lista de origen.
    let mut info = Vec::new();
    if let Some(channel) = &job.meta.channel {
        info.push(channel.clone());
    }
    if let Some(duration) = job.meta.duration {
        info.push(format_duration(duration));
    }
    let format = job.options.format;
    info.push(if format.has_quality() {
        format!("{} {}", format.label(), job.options.quality.label())
    } else {
        format.label().to_string()
    });
    if let Some(list) = &job.playlist {
        info.push(format!("de «{list}»"));
    }
    if job.state == JobState::Done
        && let Some(name) = job.output.as_deref().and_then(|p| p.file_name())
    {
        info.insert(0, name.to_string_lossy().into_owned());
    }
    ui.add(egui::Label::new(RichText::new(info.join(" · ")).small().color(weak)).truncate());

    // Línea 3: estado.
    // Sin animación a propósito: la barra solo se repinta cuando llega progreso nuevo (como mucho
    // 10 veces por segundo), así la app no gasta CPU mientras descarga.
    let progress = |ui: &mut egui::Ui, fraction: f32, text: String| {
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_height(15.0)
                .fill(theme::accent(ui.ctx()).gamma_multiply(0.85))
                .text(RichText::new(text).small().color(Color32::WHITE)),
        );
    };
    match job.state {
        JobState::Queued => {
            let text = if tools_ready { "En cola" } else { "Esperando a que estén yt-dlp y ffmpeg…" };
            ui.label(RichText::new(text).small().color(weak));
        }
        JobState::Expanding => progress(ui, 0.0, "Leyendo la lista…".into()),
        JobState::Starting => progress(ui, 0.0, "Preparando…".into()),
        JobState::Downloading => {
            let p = &job.progress;
            let mut parts = Vec::new();
            if let Some(f) = p.fraction() {
                parts.push(format!("{:.0} %", f * 100.0));
            }
            parts.push(match p.total {
                Some(total) => format!("{} de {}", human_bytes(p.downloaded), human_bytes(total)),
                None => human_bytes(p.downloaded),
            });
            if let Some(speed) = p.speed {
                parts.push(format!("{}/s", human_bytes(speed as u64)));
            }
            if let Some(eta) = p.eta.filter(|e| *e > 0) {
                parts.push(format!("quedan {}", format_duration(eta as f64)));
            }
            progress(ui, p.fraction().unwrap_or(0.0), parts.join(" · "));
        }
        JobState::Processing => {
            let stage = job.progress.stage.as_deref().map_or("Procesando…", stage_label);
            progress(ui, 1.0, stage.into());
        }
        JobState::Done => {
            ui.label(RichText::new("Terminado").small().color(weak));
        }
        JobState::Failed => {
            let (summary, detail) = job.error.as_ref().map_or(("Falló", ""), |e| (e.summary.as_str(), e.detail.as_str()));
            ui.add(egui::Label::new(RichText::new(summary).small().color(ui.visuals().error_fg_color)).truncate())
                .on_hover_text(detail);
        }
        JobState::Canceled => {
            ui.label(RichText::new("Cancelado").small().color(weak));
        }
    }
}

fn row_buttons(ui: &mut egui::Ui, job: &Job, actions: &mut Vec<Action>) {
    match job.state {
        JobState::Queued => {
            if ui.small_button("Quitar").clicked() {
                actions.push(Action::Remove(job.id));
            }
        }
        s if s.is_active() => {
            if ui.small_button("Cancelar").clicked() {
                actions.push(Action::Cancel(job.id));
            }
        }
        JobState::Failed | JobState::Canceled => {
            if ui.small_button("Quitar").clicked() {
                actions.push(Action::Remove(job.id));
            }
            if ui.small_button("Reintentar").clicked() {
                actions.push(Action::Retry(job.id));
            }
        }
        JobState::Done => {
            if ui.small_button("Quitar").on_hover_text("Quitar de la lista (el archivo no se borra)").clicked() {
                actions.push(Action::Remove(job.id));
            }
            if let Some(path) = &job.output {
                let exists = path.exists();
                if ui.add_enabled(exists, egui::Button::new("Carpeta").small()).on_disabled_hover_text("El archivo ya no está").clicked() {
                    platform::reveal(path);
                }
                if ui.add_enabled(exists, egui::Button::new("▶ Abrir").small()).clicked() {
                    platform::open(path);
                }
            }
        }
        _ => {}
    }
}

/// Nombre legible de cada paso de posprocesado de yt-dlp.
fn stage_label(processor: &str) -> &'static str {
    match processor {
        "ExtractAudio" => "Convirtiendo audio…",
        "Metadata" | "FFmpegMetadata" => "Escribiendo etiquetas…",
        "EmbedThumbnail" => "Incrustando portada…",
        "ThumbnailsConvertor" => "Preparando portada…",
        "MoveFiles" => "Guardando…",
        _ => "Procesando…",
    }
}

fn format_duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn human_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    let text = if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} kB", b / 1e3)
    } else {
        format!("{bytes} B")
    };
    text.replace('.', ",")
}

fn empty_state(ui: &mut egui::Ui, text: &str) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| ui.label(RichText::new(text).color(ui.visuals().weak_text_color()).size(15.0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_duration(19.0), "0:19");
        assert_eq!(format_duration(3725.4), "1:02:05");
        assert_eq!(human_bytes(252_182), "252 kB");
        assert_eq!(human_bytes(3_400_000), "3,4 MB");
        assert_eq!(human_bytes(512), "512 B");
    }
}

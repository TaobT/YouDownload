//! Ventana principal. En la fase 0 la cola solo recoge enlaces: el motor de descarga llega en la fase 1.

use egui::{Align, Layout, RichText, ScrollArea};

use crate::config::{AudioFormat, AudioQuality, Config, ThemePref};
use crate::links::{self, LinkKind, YoutubeLink};
use crate::paths::{AppPaths, InstallKind};
use crate::theme;
use crate::tools::{Activity, Origin, Tool, ToolManager};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Queue,
    Done,
    History,
}

struct Notice {
    text: String,
    warning: bool,
}

pub struct YouDownloadApp {
    paths: AppPaths,
    config: Config,
    tools: ToolManager,
    input: String,
    queue: Vec<YoutubeLink>,
    tab: Tab,
    notice: Option<Notice>,
}

impl YouDownloadApp {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: AppPaths, config: Config) -> Self {
        theme::install(&cc.egui_ctx, config.theme);
        let ctx = cc.egui_ctx.clone();
        let tools = ToolManager::new(paths.tool_dirs(), move || ctx.request_repaint());
        tools.check(config.ytdlp_channel, false);
        Self { paths, config, tools, input: String::new(), queue: Vec::new(), tab: Tab::Queue, notice: None }
    }

    /// Añade a la cola los enlaces que haya en `text` y deja un aviso con el resultado.
    fn add_links(&mut self, text: &str) {
        let found = links::extract(text);
        if found.is_empty() {
            self.notice = Some(Notice { text: "No se encontró ningún enlace de YouTube.".into(), warning: true });
            return;
        }
        let before = self.queue.len();
        for link in found {
            if !self.queue.iter().any(|q| q.url == link.url) {
                self.queue.push(link);
            }
        }
        let added = self.queue.len() - before;
        self.notice = Some(match added {
            0 => Notice { text: "Esos enlaces ya estaban en la cola.".into(), warning: true },
            1 => Notice { text: "Añadido 1 enlace.".into(), warning: false },
            n => Notice { text: format!("Añadidos {n} enlaces."), warning: false },
        });
        self.tab = Tab::Queue;
        tracing::info!(added, "enlaces añadidos a la cola");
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
                ui.add_enabled(false, egui::Button::new("Ajustes"))
                    .on_disabled_hover_text("Llega en la fase 1");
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
            .on_disabled_hover_text("Este formato no tiene niveles de calidad");
        });

        ui.horizontal(|ui| {
            ui.label("Carpeta");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Abrir").clicked() {
                    open_folder(&self.config.output_dir);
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

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Queue, format!("Cola ({})", self.queue.len()));
            ui.selectable_value(&mut self.tab, Tab::Done, "Completados (0)");
            ui.selectable_value(&mut self.tab, Tab::History, "Historial");
            if let Some(notice) = &self.notice {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let color = if notice.warning { ui.visuals().warn_fg_color } else { ui.visuals().weak_text_color() };
                    ui.label(RichText::new(&notice.text).color(color));
                });
            }
        });
    }

    fn queue_list(&mut self, ui: &mut egui::Ui) {
        match self.tab {
            Tab::Queue if self.queue.is_empty() => empty_state(ui, "Pega un enlace de YouTube para empezar."),
            Tab::Queue => {
                let mut remove = None;
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (i, link) in self.queue.iter().enumerate() {
                        egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                kind_badge(ui, link.kind);
                                ui.add(egui::Label::new(RichText::new(&link.url).strong()).truncate());
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("Quitar").clicked() {
                                        remove = Some(i);
                                    }
                                });
                            });
                            ui.label(
                                RichText::new("En espera · el motor de descarga llega en la fase 1")
                                    .small()
                                    .weak(),
                            );
                        });
                    }
                });
                if let Some(i) = remove {
                    self.queue.remove(i);
                }
            }
            Tab::Done => empty_state(ui, "Aquí aparecerán las descargas terminadas."),
            Tab::History => empty_state(ui, "El historial llega en la fase 2."),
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
                    InstallKind::Installed => "instalada",
                    InstallKind::Portable => "portable",
                    InstallKind::Dev => "desarrollo",
                };
                ui.label(RichText::new(format!("v{} · {kind}", env!("CARGO_PKG_VERSION"))).small().color(weak))
                    .on_hover_text(format!("Datos: {}", self.paths.data_dir.display()));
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

        let margin = egui::Margin::symmetric(14, 8);
        egui::Panel::top("header")
            .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(margin))
            .show(ui, |ui| self.header(ui));
        egui::Panel::bottom("status")
            .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(14, 4)))
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin::symmetric(14, 12)))
            .show(ui, |ui| {
                self.add_bar(ui);
                ui.separator();
                self.tabs(ui);
                self.queue_list(ui);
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

fn empty_state(ui: &mut egui::Ui, text: &str) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| ui.label(RichText::new(text).color(ui.visuals().weak_text_color()).size(15.0)));
}

fn open_folder(dir: &std::path::Path) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!("no se pudo crear {}: {e}", dir.display());
    }
    if let Err(e) = std::process::Command::new("explorer").arg(dir).spawn() {
        tracing::warn!("no se pudo abrir el explorador: {e}");
    }
}

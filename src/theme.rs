//! Aspecto de la app: color de acento, tipografía y espaciado para los temas claro y oscuro.

use egui::{Color32, CornerRadius, FontFamily, FontId, TextStyle, Theme, vec2};

use crate::config::ThemePref;

/// Coral del icono, para el tema oscuro.
pub const ACCENT_DARK: Color32 = Color32::from_rgb(255, 107, 107);
/// Frambuesa más oscuro, legible sobre fondo claro.
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(200, 40, 100);

pub fn accent(ctx: &egui::Context) -> Color32 {
    match ctx.theme() {
        Theme::Dark => ACCENT_DARK,
        Theme::Light => ACCENT_LIGHT,
    }
}

/// Se llama una vez al arrancar.
pub fn install(ctx: &egui::Context, pref: ThemePref) {
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            let accent = if theme == Theme::Dark { ACCENT_DARK } else { ACCENT_LIGHT };
            let v = &mut style.visuals;
            v.selection.bg_fill = accent.gamma_multiply(if theme == Theme::Dark { 0.55 } else { 0.35 });
            v.selection.stroke.color = if theme == Theme::Dark { Color32::WHITE } else { Color32::BLACK };
            v.hyperlink_color = accent;
            v.window_corner_radius = CornerRadius::same(10);
            for w in [
                &mut v.widgets.noninteractive,
                &mut v.widgets.inactive,
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                w.corner_radius = CornerRadius::same(6);
            }

            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.button_padding = vec2(10.0, 5.0);
            style.spacing.interact_size.y = 26.0;
            style.text_styles = [
                (TextStyle::Heading, FontId::new(22.0, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(14.5, FontFamily::Proportional)),
                (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
                (TextStyle::Monospace, FontId::new(13.5, FontFamily::Monospace)),
            ]
            .into();
        });
    }
    apply(ctx, pref);
}

pub fn apply(ctx: &egui::Context, pref: ThemePref) {
    ctx.set_theme(match pref {
        ThemePref::System => egui::ThemePreference::System,
        ThemePref::Light => egui::ThemePreference::Light,
        ThemePref::Dark => egui::ThemePreference::Dark,
    });
}

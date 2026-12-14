use std::fs;
use std::path::Path;
use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

pub const BG_DEEP: Color32 = Color32::from_rgb(12, 14, 22);
pub const BG_PANEL: Color32 = Color32::from_rgb(20, 23, 36);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(29, 34, 52);
pub const ACCENT_PRIMARY: Color32 = Color32::from_rgb(122, 162, 247);
pub const ACCENT_GOLD: Color32 = Color32::from_rgb(224, 175, 104);
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(158, 206, 106);
pub const ACCENT_SAKURA: Color32 = Color32::from_rgb(247, 118, 142);
pub const TEXT_MAIN: Color32 = Color32::from_rgb(235, 240, 252);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(148, 158, 186);

pub fn apply_mirukana_theme(ctx: &egui::Context) {
    setup_japanese_fonts(ctx);

    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_ELEVATED;
    visuals.extreme_bg_color = BG_DEEP;
    visuals.faint_bg_color = Color32::from_rgb(25, 29, 44);
    visuals.override_text_color = Some(TEXT_MAIN);
    visuals.selection.bg_fill = ACCENT_PRIMARY.gamma_multiply(0.32);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_PRIMARY);

    let radius = CornerRadius::same(8);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.widgets.noninteractive.corner_radius = radius;
    visuals.widgets.inactive.corner_radius = radius;
    visuals.widgets.hovered.corner_radius = radius;
    visuals.widgets.active.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(32, 37, 56);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(44, 51, 77);
    visuals.widgets.active.bg_fill = Color32::from_rgb(56, 66, 98);

    // Visible control outlines (checkboxes, combo boxes, text fields) on the dark background.
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(86, 96, 130));
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_PRIMARY.gamma_multiply(0.85));
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_PRIMARY);
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgb(52, 60, 88));

    ctx.set_visuals(visuals);
}

fn setup_japanese_fonts(ctx: &egui::Context) {
    let candidates = [
        // Polices locales éventuelles dans le dossier de l'app
        "fonts/NotoSansCJKjp-Regular.otf",
        "fonts/NotoSansJP-Regular.ttf",
        // Polices japonaises natives Windows
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\YuGothM.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        // Polices Linux / macOS courantes
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
    ];

    for path_str in candidates {
        let p = Path::new(path_str);
        if p.exists()
            && let Ok(bytes) = fs::read(p)
        {
            let mut fonts = FontDefinitions::default();
            fonts.font_data.insert(
                "jp_fallback".to_owned(),
                Arc::new(FontData::from_owned(bytes)),
            );
            if let Some(prop) = fonts.families.get_mut(&FontFamily::Proportional) {
                prop.push("jp_fallback".to_owned());
            }
            if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
                mono.push("jp_fallback".to_owned());
            }
            ctx.set_fonts(fonts);
            log::info!("Police japonaise chargée depuis {}", p.display());
            break;
        }
    }
}

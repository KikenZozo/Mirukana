#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod demo;
mod official;
mod paths;
mod streaming;
mod sublang;
mod theme;
mod whisper;

use app::MirukanaApp;
use eframe::egui;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_title("Mirukana 見る仮名 — lecteur d'anime pour l'immersion japonaise")
            .with_icon(build_mirukana_icon())
            .with_inner_size([1380.0, 820.0])
            .with_min_inner_size([920.0, 560.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "Mirukana",
        native_options,
        Box::new(|cc| Ok(Box::new(MirukanaApp::new(cc)))),
    )
}

/// Génère en mémoire une icône 64×64 anti-aliasée indigo/sakura avec un symbole Play cinéma.
fn build_mirukana_icon() -> egui::IconData {
    const SIZE: usize = 64;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let nx = fx / SIZE as f32;
            let ny = fy / SIZE as f32;

            // Carré arrondi (SDF)
            let half = 28.0f32;
            let rad = 14.0f32;
            let dx = (fx - 32.0).abs() - (half - rad);
            let dy = (fy - 32.0).abs() - (half - rad);
            let outside = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0) - rad;
            let alpha_bg = (0.5 - outside).clamp(0.0, 1.0);

            // Dégradé indigo -> sakura
            let t = (nx * 0.65 + ny * 0.55).clamp(0.0, 1.0);
            let mut r = 82.0 * (1.0 - t) + 232.0 * t;
            let mut g = 114.0 * (1.0 - t) + 104.0 * t;
            let mut b = 244.0 * (1.0 - t) + 148.0 * t;

            // Triangle Play blanc centré : sommets (24,18), (24,46), (47,32)
            let in_play = point_in_triangle_aa(fx, fy, (24.0, 18.0), (24.0, 46.0), (47.0, 32.0));
            if in_play > 0.0 {
                r = r * (1.0 - in_play) + 255.0 * in_play;
                g = g * (1.0 - in_play) + 255.0 * in_play;
                b = b * (1.0 - in_play) + 255.0 * in_play;
            }

            let idx = (y * SIZE + x) * 4;
            rgba[idx] = r.round() as u8;
            rgba[idx + 1] = g.round() as u8;
            rgba[idx + 2] = b.round() as u8;
            rgba[idx + 3] = (alpha_bg * 255.0).round() as u8;
        }
    }

    egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

fn point_in_triangle_aa(
    px: f32,
    py: f32,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
) -> f32 {
    let edge = |p0: (f32, f32), p1: (f32, f32)| -> f32 {
        let ex = p1.0 - p0.0;
        let ey = p1.1 - p0.1;
        let len = ex.hypot(ey).max(1.0);
        ((px - p0.0) * ey - (py - p0.1) * ex) / len
    };
    let d1 = edge(a, b);
    let d2 = edge(b, c);
    let d3 = edge(c, a);
    let signed_dist = d1.min(d2).min(d3);
    (signed_dist + 0.6).clamp(0.0, 1.0)
}

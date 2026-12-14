//! Netflix / Prime-Video style browsing screens: nav bar, hero carousel, poster rows with
//! scroll arrows, search results, detail page. Everything is painted by hand (no emoji
//! dependency) so it looks the same on every machine.

use eframe::egui::epaint::Mesh;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};

use super::*;

const PAD: f32 = 44.0;
const CARD_W: f32 = 170.0;
const CARD_H: f32 = 252.0;
const NAV_H: f32 = 64.0;

/// What the home screen asks the app to do.
#[derive(Default)]
pub struct DiscoverOutput {
    pub play: Option<(CatalogAnime, u32)>,
    pub goto_player: bool,
}

struct HeroItem {
    anime: CatalogAnime,
    episode: u32,
    resume: bool,
    rank: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Pill {
    Light,
    Glass,
    Accent,
}

// ------------------------------------------------------------------------------------ helpers

/// "Cover" crop: the UV rectangle that fills `target` from a texture of size `tex`.
fn cover_uv(tex: Vec2, target: Vec2, x_bias: f32, y_bias: f32) -> Rect {
    let src = tex.x / tex.y.max(1.0);
    let dst = target.x / target.y.max(1.0);
    if src > dst {
        let w = dst / src;
        let left = (1.0 - w) * x_bias;
        Rect::from_min_max(Pos2::new(left, 0.0), Pos2::new(left + w, 1.0))
    } else {
        let h = src / dst;
        let top = (1.0 - h) * y_bias;
        Rect::from_min_max(Pos2::new(0.0, top), Pos2::new(1.0, top + h))
    }
}

/// Smooth four-corner gradient (premultiplied colors).
fn gradient(painter: &egui::Painter, rect: Rect, tl: Color32, tr: Color32, br: Color32, bl: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(rect.left_top(), tl);
    m.colored_vertex(rect.right_top(), tr);
    m.colored_vertex(rect.right_bottom(), br);
    m.colored_vertex(rect.left_bottom(), bl);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(m));
}

fn black(alpha: u8) -> Color32 {
    Color32::from_black_alpha(alpha)
}

fn play_triangle(painter: &egui::Painter, center: Pos2, h: f32, color: Color32) {
    let w = h * 0.86;
    painter.add(Shape::convex_polygon(
        vec![
            Pos2::new(center.x - w * 0.4, center.y - h / 2.0),
            Pos2::new(center.x - w * 0.4, center.y + h / 2.0),
            Pos2::new(center.x + w * 0.6, center.y),
        ],
        color,
        Stroke::NONE,
    ));
}

fn pill(ui: &mut Ui, label: &str, kind: Pill, play_icon: bool) -> egui::Response {
    let (fill, hover, text) = match kind {
        Pill::Light => (Color32::from_gray(238), Color32::WHITE, Color32::from_gray(18)),
        Pill::Glass => (Color32::from_white_alpha(44), Color32::from_white_alpha(78), Color32::WHITE),
        Pill::Accent => (ACCENT_PRIMARY, ACCENT_PRIMARY.gamma_multiply(1.15), BG_DEEP),
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(15.5), text);
    let icon_w = if play_icon { 24.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + icon_w + 40.0, 42.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(21), if resp.hovered() { hover } else { fill });
        let mut x = rect.min.x + 20.0;
        if play_icon {
            play_triangle(p, Pos2::new(x + 6.0, rect.center().y), 15.0, text);
            x += icon_w;
        }
        p.galley(Pos2::new(x, rect.center().y - galley.size().y / 2.0), galley, text);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn magnifier(painter: &egui::Painter, c: Pos2, color: Color32) {
    painter.circle_stroke(c + Vec2::new(-1.5, -1.5), 5.5, Stroke::new(1.8, color));
    painter.line_segment([c + Vec2::new(2.5, 2.5), c + Vec2::new(7.5, 7.5)], Stroke::new(2.0, color));
}

fn chevron(painter: &egui::Painter, c: Pos2, left: bool, color: Color32) {
    let d = if left { 1.0 } else { -1.0 };
    painter.line_segment([c + Vec2::new(-6.0 * d, 0.0), c + Vec2::new(6.0 * d, -13.0)], Stroke::new(3.0, color));
    painter.line_segment([c + Vec2::new(-6.0 * d, 0.0), c + Vec2::new(6.0 * d, 13.0)], Stroke::new(3.0, color));
}

fn chip(ui: &mut Ui, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.5), Color32::from_gray(225));
    let (rect, _) = ui.allocate_exact_size(galley.size() + Vec2::new(18.0, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(12), Color32::from_white_alpha(30));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

fn meta_line(a: &CatalogAnime) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = a.average_score {
        parts.push(format!("★ {:.1}", s as f32 / 10.0));
    }
    if let Some(y) = a.year {
        parts.push(y.to_string());
    }
    parts.push(format!("{} épisodes", a.available_episodes()));
    parts.join("   ·   ")
}

impl StreamState {
    /// Loads and paints an image "cover"-cropped into `rect` (skeleton shimmer while loading).
    fn paint_image(&self, ui: &Ui, rect: Rect, id: u32, banner: bool, radius: u8, y_bias: f32) {
        self.paint_image_at(ui, rect, id, banner, radius, 0.5, y_bias);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_image_at(&self, ui: &Ui, rect: Rect, id: u32, banner: bool, radius: u8, x_bias: f32, y_bias: f32) {
        let r = CornerRadius::same(radius);
        match self.textures.get(&(id, banner)) {
            Some(t) => {
                let uv = cover_uv(t.resolution_vec2(), rect.size(), x_bias, y_bias);
                egui::Image::from_texture((t.id(), rect.size())).uv(uv).corner_radius(r).paint_at(ui, rect);
            }
            None => {
                let t = ui.input(|i| i.time) as f32;
                let k = 0.5 + 0.5 * (t * 2.2).sin();
                let c = Color32::from_rgb(
                    (24.0 + 12.0 * k) as u8,
                    (28.0 + 12.0 * k) as u8,
                    (42.0 + 16.0 * k) as u8,
                );
                ui.painter().rect_filled(rect, r, c);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
    }

    // ------------------------------------------------------------------ entry point

    pub fn render_discover(
        &mut self,
        ui: &mut Ui,
        recent: &[RecentEntry],
        watch_progress: &dyn Fn(&str) -> Option<f32>,
        now_playing: bool,
    ) -> DiscoverOutput {
        let ctx = ui.ctx().clone();
        if !self.loaded_home && self.rows_rx.is_none() {
            self.load_home(&ctx);
        }
        let mut out = DiscoverOutput::default();
        let mut open: Option<CatalogAnime> = None;

        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, 0.0, BG_DEEP);

        // ----- page content (scrolls under the nav bar)
        let scrolled;
        if let Some(anime) = self.detail.clone() {
            scrolled = self.render_detail(&ctx, ui, &anime, watch_progress, &mut out);
        } else if self.search_active {
            scrolled = self.render_search(&ctx, ui, &mut out, &mut open);
        } else if self.category.is_some() {
            scrolled = self.render_category(&ctx, ui, &mut open);
        } else {
            scrolled = self.render_home(&ctx, ui, recent, watch_progress, &mut out, &mut open);
        }

        // ----- nav bar (always on top)
        let nav_rect = Rect::from_min_size(full.min, Vec2::new(full.width(), NAV_H));
        let nav = self.render_nav(ui, nav_rect, scrolled, now_playing);
        if nav.home {
            self.detail = None;
            self.search_active = false;
            self.category = None;
            self.query.clear();
        }
        if nav.search {
            self.detail = None;
            self.run_search(&ctx);
        }
        if nav.goto_player {
            out.goto_player = true;
        }

        if let Some(a) = open {
            self.open_detail(&ctx, a);
        }
        out
    }

    // ------------------------------------------------------------------ nav bar

    fn render_nav(&mut self, ui: &mut Ui, rect: Rect, scrolled: f32, now_playing: bool) -> NavAction {
        let mut act = NavAction::default();
        let solid = (scrolled / 140.0).clamp(0.0, 1.0);
        let painter = ui.painter_at(rect.expand2(Vec2::new(0.0, 30.0)));
        let top = Color32::from_rgba_premultiplied(
            (BG_DEEP.r() as f32 * (0.55 + 0.45 * solid)) as u8,
            (BG_DEEP.g() as f32 * (0.55 + 0.45 * solid)) as u8,
            (BG_DEEP.b() as f32 * (0.55 + 0.45 * solid)) as u8,
            (140.0 + 115.0 * solid) as u8,
        );
        let bottom = Color32::from_rgba_premultiplied(
            (BG_DEEP.r() as f32 * solid) as u8,
            (BG_DEEP.g() as f32 * solid) as u8,
            (BG_DEEP.b() as f32 * solid) as u8,
            (255.0 * solid) as u8,
        );
        gradient(&painter, rect, top, top, bottom, bottom);

        let inner = Rect::from_min_max(
            Pos2::new(rect.min.x + PAD, rect.min.y + 10.0),
            Pos2::new(rect.max.x - PAD, rect.max.y - 10.0),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        child.spacing_mut().item_spacing.x = 14.0;

        // logo → home
        let logo = child.add(
            egui::Label::new(RichText::new("見る仮名").size(24.0).strong().color(ACCENT_PRIMARY))
                .sense(Sense::click()),
        );
        child.label(RichText::new("MIRUKANA").size(13.5).strong().color(Color32::from_gray(210)));
        if logo.clicked() {
            act.home = true;
        }
        if logo.hovered() {
            child.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        child.add_space(10.0);
        let home_tab = child.add(
            egui::Label::new(RichText::new("Accueil").size(15.0).color(Color32::from_gray(235))).sense(Sense::click()),
        );
        if home_tab.clicked() {
            act.home = true;
        }

        // right side
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if pill(ui, "Réglages", Pill::Glass, false).clicked() {
                self.show_settings = true;
            }
            if now_playing && pill(ui, "En lecture", Pill::Accent, true).clicked() {
                act.goto_player = true;
            }
            // search field (pill)
            let width = 330.0;
            let (frame_rect, _) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::hover());
            let focused_id = Id::unique("nav_search");
            let focused = ui.memory(|m| m.has_focus(focused_id));
            ui.painter().rect_filled(frame_rect, CornerRadius::same(19), Color32::from_white_alpha(if focused { 40 } else { 26 }));
            ui.painter().rect_stroke(
                frame_rect,
                CornerRadius::same(19),
                Stroke::new(1.0, if focused { ACCENT_PRIMARY } else { Color32::from_white_alpha(40) }),
                StrokeKind::Inside,
            );
            magnifier(ui.painter(), Pos2::new(frame_rect.min.x + 20.0, frame_rect.center().y - 1.0), Color32::from_gray(190));
            let edit_rect = Rect::from_min_max(
                Pos2::new(frame_rect.min.x + 38.0, frame_rect.min.y + 2.0),
                Pos2::new(frame_rect.max.x - 36.0, frame_rect.max.y - 2.0),
            );
            let r = ui.put(
                edit_rect,
                egui::TextEdit::singleline(&mut self.query)
                    .id(focused_id)
                    .frame(egui::Frame::NONE)
                    .hint_text("Chercher un anime…")
                    .font(FontId::proportional(15.0))
                    .align(Align2::LEFT_CENTER),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                act.search = true;
            }
            if !self.query.is_empty() {
                let x_rect = Rect::from_center_size(Pos2::new(frame_rect.max.x - 18.0, frame_rect.center().y), Vec2::splat(22.0));
                let xr = ui.interact(x_rect, Id::unique("nav_clear"), Sense::click());
                let c = if xr.hovered() { Color32::WHITE } else { Color32::from_gray(160) };
                ui.painter().line_segment([x_rect.center() + Vec2::new(-4.5, -4.5), x_rect.center() + Vec2::new(4.5, 4.5)], Stroke::new(1.8, c));
                ui.painter().line_segment([x_rect.center() + Vec2::new(-4.5, 4.5), x_rect.center() + Vec2::new(4.5, -4.5)], Stroke::new(1.8, c));
                if xr.clicked() {
                    self.query.clear();
                    act.home = true;
                }
            }
            if self.catalog_busy {
                ui.spinner();
            }
        });
        act
    }

    // ------------------------------------------------------------------ home

    fn hero_items(&self, recent: &[RecentEntry]) -> Vec<HeroItem> {
        let mut v = Vec::new();
        if let Some(r) = recent.first() {
            v.push(HeroItem { anime: r.anime.clone(), episode: r.episode, resume: true, rank: 0 });
        }
        if let Some(row) = self.rows.first() {
            for (i, a) in row.items.iter().filter(|a| !a.banner_url.is_empty()).take(5).enumerate() {
                if recent.first().is_some_and(|r| r.anime.id == a.id) {
                    continue;
                }
                v.push(HeroItem { anime: a.clone(), episode: 1, resume: false, rank: i + 1 });
            }
        }
        v
    }

    fn render_home(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        recent: &[RecentEntry],
        watch_progress: &dyn Fn(&str) -> Option<f32>,
        out: &mut DiscoverOutput,
        open: &mut Option<CatalogAnime>,
    ) -> f32 {
        let mut offset = 0.0;
        let res = ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = ui.available_width();

            // ----- hero carousel
            let items = self.hero_items(recent);
            if !items.is_empty() {
                let h = (ui.ctx().content_rect().height() * 0.58).clamp(360.0, 540.0);
                match self.render_hero(ctx, ui, &items, width, h) {
                    HeroAction::Play(a, ep) => out.play = Some((a, ep)),
                    HeroAction::Details(a) => *open = Some(a),
                    HeroAction::None => {}
                }
            } else {
                ui.add_space(NAV_H + 20.0);
                if self.catalog_busy {
                    // skeleton hero
                    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 340.0), Sense::hover());
                    self.paint_image(ui, r, 0, true, 0, 0.0);
                }
            }

            // ----- rows
            let negative = if items.is_empty() { 24.0 } else { 34.0 };
            ui.add_space(-negative);
            egui::Frame::NONE.inner_margin(Margin::symmetric(PAD as i8, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if !recent.is_empty() {
                    let entries: Vec<(&CatalogAnime, u32, Option<f32>)> = recent
                        .iter()
                        .map(|r| (&r.anime, r.episode, watch_progress(&media_key(r.anime.id, r.episode))))
                        .collect();
                    if let Some((a, ep)) = self.row_resume(ctx, ui, "Reprendre", &entries) {
                        out.play = Some((a, ep));
                    }
                }
                let rows = std::mem::take(&mut self.rows);
                let mut see_all = None;
                for r in &rows {
                    let (clicked, all) = self.row(ctx, ui, r.title, &r.items);
                    if let Some(a) = clicked {
                        *open = Some(a);
                    }
                    if all {
                        see_all = Some((r.key, r.title));
                    }
                }
                self.rows = rows;
                if let Some((key, title)) = see_all {
                    self.open_category(ctx, key, title);
                }

                if self.rows.is_empty() && !self.catalog_busy {
                    ui.add_space(60.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Impossible de charger le catalogue (AniList).").size(16.0).color(TEXT_MUTED));
                        ui.add_space(10.0);
                        if pill(ui, "Réessayer", Pill::Light, false).clicked() {
                            self.loaded_home = false;
                        }
                    });
                }
                ui.add_space(50.0);
            });
        });
        offset += res.state.clamped_offset().y;
        offset
    }

    fn render_hero(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        items: &[HeroItem],
        width: f32,
        height: f32,
    ) -> HeroAction {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

        // rotation (paused while the mouse is over the hero)
        let now = ui.input(|i| i.time);
        if self.hero_idx >= items.len() {
            self.hero_idx = 0;
        }
        if resp.hovered() || self.hero_t0 == 0.0 {
            self.hero_t0 = now;
        }
        if now - self.hero_t0 > 9.0 && items.len() > 1 {
            self.hero_idx = (self.hero_idx + 1) % items.len();
            self.hero_t0 = now;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(900));

        let it = &items[self.hero_idx];
        let a = &it.anime;
        self.request_img(ctx, a, true);
        self.request_img(ctx, a, false);
        // warm the next slide
        let next = &items[(self.hero_idx + 1) % items.len()].anime;
        let next = next.clone();
        self.request_img(ctx, &next, true);

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, BG_PANEL);
        if self.textures.contains_key(&(a.id, true)) {
            self.paint_image(ui, rect, a.id, true, 0, 0.2);
        } else if self.textures.contains_key(&(a.id, false)) {
            self.paint_image(ui, rect, a.id, false, 0, 0.25);
        } else {
            self.paint_image(ui, rect, a.id, true, 0, 0.0);
        }
        // readability gradients: left → right, and bottom fade into the page background
        gradient(&painter, rect, black(225), black(25), black(25), black(225));
        let fade = Rect::from_min_max(Pos2::new(rect.min.x, rect.max.y - height * 0.45), rect.max);
        gradient(&painter, fade, Color32::TRANSPARENT, Color32::TRANSPARENT, BG_DEEP, BG_DEEP);
        gradient(
            &painter,
            Rect::from_min_size(rect.min, Vec2::new(rect.width(), 120.0)),
            black(150),
            black(150),
            Color32::TRANSPARENT,
            Color32::TRANSPARENT,
        );

        // text block
        let text_w = (rect.width() * 0.5).clamp(320.0, 620.0);
        let block = Rect::from_min_max(
            Pos2::new(rect.min.x + PAD, rect.min.y + height * 0.24),
            Pos2::new(rect.min.x + PAD + text_w, rect.max.y - 46.0),
        );
        let mut act = HeroAction::None;
        let mut child = ui.new_child(UiBuilder::new().max_rect(block).layout(Layout::bottom_up(Align::Min)));
        child.spacing_mut().item_spacing.y = 10.0;
        // bottom_up: first widget is at the bottom
        child.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let label = if it.resume { format!("Reprendre l'épisode {}", it.episode) } else { "Lecture".to_string() };
            if pill(ui, &label, Pill::Light, true).clicked() {
                act = HeroAction::Play(a.clone(), it.episode);
            }
            if pill(ui, "Plus d'infos", Pill::Glass, false).clicked() {
                act = HeroAction::Details(a.clone());
            }
        });
        if !a.description.is_empty() {
            child.label(RichText::new(truncate_chars(&a.description, 210)).size(14.5).color(Color32::from_gray(215)));
        }
        child.label(RichText::new(meta_line(a)).size(14.0).color(Color32::from_gray(200)));
        child.label(RichText::new(a.display_title()).size(40.0).strong().color(Color32::WHITE));
        child.label(
            RichText::new(if it.resume {
                "REPRENDRE".to_string()
            } else {
                format!("N°{} DES TENDANCES", it.rank)
            })
            .size(12.5)
            .strong()
            .color(ACCENT_GOLD),
        );

        // carousel dots
        if items.len() > 1 {
            let n = items.len();
            let total = n as f32 * 18.0;
            let start = Pos2::new(rect.max.x - PAD - total, rect.max.y - 54.0);
            for i in 0..n {
                let r = Rect::from_min_size(Pos2::new(start.x + i as f32 * 18.0, start.y), Vec2::new(18.0, 18.0));
                let rr = ui.interact(r, Id::unique(("hero_dot", i)), Sense::click());
                let active = i == self.hero_idx;
                let w = if active { 16.0 } else { 7.0 };
                ui.painter().rect_filled(
                    Rect::from_center_size(r.center(), Vec2::new(w, 6.0)),
                    CornerRadius::same(3),
                    if active { Color32::WHITE } else { Color32::from_white_alpha(90) },
                );
                if rr.clicked() {
                    self.hero_idx = i;
                    self.hero_t0 = now;
                }
            }
        }
        act
    }

    // ------------------------------------------------------------------ poster rows

    /// A poster row. Returns the clicked title and whether "Voir tout" was clicked.
    fn row(&mut self, ctx: &egui::Context, ui: &mut Ui, title: &str, items: &[CatalogAnime]) -> (Option<CatalogAnime>, bool) {
        let mut clicked = None;
        let see_all = self.row_scroll(ctx, ui, title, items.len(), true, |this, ui, i| {
            let a = &items[i];
            if this.card(ctx, ui, a, Vec2::new(CARD_W, CARD_H), CardKind::Plain).clicked() {
                clicked = Some(a.clone());
            }
        });
        (clicked, see_all)
    }

    fn row_resume(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        title: &str,
        entries: &[(&CatalogAnime, u32, Option<f32>)],
    ) -> Option<(CatalogAnime, u32)> {
        let mut clicked = None;
        self.row_scroll(ctx, ui, title, entries.len(), false, |this, ui, i| {
            let (a, ep, frac) = &entries[i];
            if this.card(ctx, ui, a, Vec2::new(CARD_W, CARD_H), CardKind::Resume(*ep, *frac)).clicked() {
                clicked = Some(((*a).clone(), *ep));
            }
        });
        clicked
    }

    /// Row title + horizontally scrolling cards + hover arrows.
    fn row_scroll(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        title: &str,
        count: usize,
        with_see_all: bool,
        mut item: impl FnMut(&mut Self, &mut Ui, usize),
    ) -> bool {
        ui.add_space(22.0);
        let mut see_all = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(21.0).strong().color(TEXT_MAIN));
            if with_see_all {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = ui
                        .add(egui::Label::new(RichText::new("Voir tout ›").size(14.5).strong().color(ACCENT_PRIMARY)).sense(Sense::click()))
                        .on_hover_text("Afficher toute la catégorie");
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    see_all = r.clicked();
                });
            }
        });
        ui.add_space(10.0);

        let mut area = ScrollArea::horizontal()
            .id_salt(("row", title))
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if let Some((key, off)) = &self.row_cmd
            && key == title
        {
            area = area.horizontal_scroll_offset(*off);
            self.row_cmd = None;
        }
        let res = area.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                for i in 0..count {
                    item(self, ui, i);
                }
            });
        });

        // arrows
        let rect = res.inner_rect;
        let offset = res.state.clamped_offset().x;
        let max_off = (res.content_size.x - rect.width()).max(0.0);
        let hovered = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| rect.contains(p));
        if hovered {
            for left in [true, false] {
                if (left && offset < 1.0) || (!left && offset >= max_off - 1.0) {
                    continue;
                }
                let w = 46.0;
                let r = if left {
                    Rect::from_min_size(rect.min, Vec2::new(w, rect.height()))
                } else {
                    Rect::from_min_size(Pos2::new(rect.max.x - w, rect.min.y), Vec2::new(w, rect.height()))
                };
                let id = Id::unique(("row_arrow", title, left));
                let rr = ui.interact(r, id, Sense::click());
                let a = if rr.hovered() { 215 } else { 150 };
                let (c1, c2) = if left { (black(a), Color32::TRANSPARENT) } else { (Color32::TRANSPARENT, black(a)) };
                gradient(ui.painter(), r, c1, c2, c2, c1);
                chevron(ui.painter(), r.center(), left, if rr.hovered() { Color32::WHITE } else { Color32::from_gray(210) });
                if rr.clicked() {
                    let target = if left { offset - rect.width() * 0.85 } else { offset + rect.width() * 0.85 };
                    self.row_cmd = Some((title.to_string(), target.clamp(0.0, max_off)));
                    ctx.request_repaint();
                }
            }
        }
        see_all
    }

    /// A poster card with hover pop-out information.
    fn card(&mut self, ctx: &egui::Context, ui: &mut Ui, a: &CatalogAnime, size: Vec2, kind: CardKind) -> egui::Response {
        self.request_img(ctx, a, false);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let hovered = resp.hovered();
        let draw_rect = if hovered { rect.expand(4.0) } else { rect };
        let radius = 10;
        self.paint_image(ui, draw_rect, a.id, false, radius, 0.0);

        let p = ui.painter();
        let always_title = matches!(kind, CardKind::Titled | CardKind::Resume(..));
        if hovered || always_title {
            let band_h = if hovered { draw_rect.height() * 0.62 } else { 92.0 };
            let band = Rect::from_min_max(Pos2::new(draw_rect.min.x, draw_rect.max.y - band_h), draw_rect.max);
            gradient(p, band, Color32::TRANSPARENT, Color32::TRANSPARENT, black(235), black(235));
            let title = p.layout(
                a.display_title().to_string(),
                FontId::proportional(14.5),
                Color32::WHITE,
                draw_rect.width() - 20.0,
            );
            let mut y = draw_rect.max.y - 12.0;
            // extra line (hover): meta
            if hovered {
                let sub = match kind {
                    CardKind::Resume(ep, _) => format!("Épisode {ep}"),
                    _ => {
                        let mut s = String::new();
                        if let Some(sc) = a.average_score {
                            s.push_str(&format!("★ {:.1}", sc as f32 / 10.0));
                        }
                        if let Some(g) = a.genres.first() {
                            if !s.is_empty() {
                                s.push_str("  ·  ");
                            }
                            s.push_str(g);
                        }
                        s
                    }
                };
                let g = p.layout_no_wrap(sub, FontId::proportional(12.0), Color32::from_gray(200));
                y -= g.size().y;
                p.galley(Pos2::new(draw_rect.min.x + 10.0, y), g, Color32::WHITE);
                y -= 4.0;
            } else if let CardKind::Resume(ep, _) = kind {
                let g = p.layout_no_wrap(format!("Épisode {ep}"), FontId::proportional(12.0), ACCENT_GOLD);
                y -= g.size().y;
                p.galley(Pos2::new(draw_rect.min.x + 10.0, y), g, Color32::WHITE);
                y -= 4.0;
            }
            // keep a bottom margin for the progress bar
            if let CardKind::Resume(_, Some(_)) = kind {
                y -= 6.0;
            }
            let ty = y - title.size().y;
            p.galley(Pos2::new(draw_rect.min.x + 10.0, ty), title, Color32::WHITE);
        }
        if let CardKind::Resume(_, Some(f)) = kind {
            let bar = Rect::from_min_max(
                Pos2::new(draw_rect.min.x + 10.0, draw_rect.max.y - 9.0),
                Pos2::new(draw_rect.max.x - 10.0, draw_rect.max.y - 5.0),
            );
            p.rect_filled(bar, CornerRadius::same(2), Color32::from_white_alpha(60));
            let mut done = bar;
            done.max.x = bar.min.x + bar.width() * f.clamp(0.0, 1.0);
            p.rect_filled(done, CornerRadius::same(2), ACCENT_SAKURA);
        }
        if hovered {
            p.rect_stroke(draw_rect, CornerRadius::same(radius), Stroke::new(2.0, Color32::from_white_alpha(230)), StrokeKind::Outside);
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        } else if kind == CardKind::Titled {
            // score badge
            if let Some(sc) = a.average_score {
                let g = p.layout_no_wrap(format!("★ {:.1}", sc as f32 / 10.0), FontId::proportional(12.0), ACCENT_GOLD);
                let br = Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), g.size() + Vec2::new(12.0, 6.0));
                p.rect_filled(br, CornerRadius::same(10), black(170));
                p.galley(br.min + Vec2::new(6.0, 3.0), g, ACCENT_GOLD);
            }
        }
        resp
    }

    // ------------------------------------------------------------------ search

    fn render_search(&mut self, ctx: &egui::Context, ui: &mut Ui, out: &mut DiscoverOutput, open: &mut Option<CatalogAnime>) -> f32 {
        let res = ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(NAV_H + 14.0);
            let items = std::mem::take(&mut self.results);
            egui::Frame::NONE.inner_margin(Margin::symmetric(PAD as i8, 0)).show(ui, |ui| {
                ui.label(
                    RichText::new(format!("Résultats pour « {} »", self.query.trim()))
                        .size(24.0)
                        .strong()
                        .color(TEXT_MAIN),
                );
                ui.add_space(14.0);

                if let Some(top) = items.first() {
                    match self.feature_card(ctx, ui, top) {
                        HeroAction::Play(a, ep) => out.play = Some((a, ep)),
                        HeroAction::Details(a) => *open = Some(a),
                        HeroAction::None => {}
                    }
                    ui.add_space(26.0);
                }

                if items.len() > 1 {
                    ui.label(RichText::new("Plus de résultats").size(19.0).strong().color(TEXT_MAIN));
                    ui.add_space(12.0);
                    let gap = 16.0;
                    let avail = ui.available_width();
                    let cols = (((avail + gap) / (CARD_W + gap)).floor() as usize).max(1);
                    let w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
                    let h = w * CARD_H / CARD_W;
                    for chunk in items[1..].chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for a in chunk {
                                if self.card(ctx, ui, a, Vec2::new(w, h), CardKind::Titled).clicked() {
                                    *open = Some(a.clone());
                                }
                            }
                        });
                        ui.add_space(gap);
                    }
                }
                if items.is_empty() && !self.catalog_busy {
                    ui.add_space(40.0);
                    ui.label(RichText::new("Aucun anime trouvé. Essaie une autre orthographe ou le titre japonais.").size(16.0).color(TEXT_MUTED));
                }
                ui.add_space(40.0);
            });
            self.results = items;
        });
        res.state.clamped_offset().y
    }

    /// "Voir tout": the whole category as a grid, 30 more titles per click on "Charger plus".
    fn render_category(&mut self, ctx: &egui::Context, ui: &mut Ui, open: &mut Option<CatalogAnime>) -> f32 {
        let res = ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(NAV_H + 14.0);
            let Some(cv) = self.category.take() else { return };
            let mut back = false;
            let mut more = false;
            egui::Frame::NONE.inner_margin(Margin::symmetric(PAD as i8, 0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let r = ui.add(egui::Label::new(RichText::new("‹ Parcourir").size(14.5).strong().color(ACCENT_PRIMARY)).sense(Sense::click()));
                    if r.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    back = r.clicked();
                });
                ui.add_space(6.0);
                ui.label(RichText::new(cv.title).size(26.0).strong().color(TEXT_MAIN));
                ui.add_space(14.0);

                let gap = 16.0;
                let avail = ui.available_width();
                let cols = (((avail + gap) / (CARD_W + gap)).floor() as usize).max(1);
                let w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
                let h = w * CARD_H / CARD_W;
                for chunk in cv.items.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for a in chunk {
                            if self.card(ctx, ui, a, Vec2::new(w, h), CardKind::Titled).clicked() {
                                *open = Some(a.clone());
                            }
                        }
                    });
                    ui.add_space(gap);
                }
                ui.add_space(8.0);
                if cv.rx.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Chargement…").color(TEXT_MUTED));
                    });
                } else if cv.has_next {
                    if pill(ui, "Charger plus", Pill::Light, false).clicked() {
                        more = true;
                    }
                } else if cv.items.is_empty() {
                    ui.label(RichText::new("Rien à afficher pour cette catégorie.").size(16.0).color(TEXT_MUTED));
                }
                ui.add_space(50.0);
            });
            self.category = (!back).then_some(cv);
            if more {
                self.more_category(ctx);
            }
        });
        res.state.clamped_offset().y
    }

    /// Large "top result" card: banner background, poster, title, synopsis, actions.
    fn feature_card(&mut self, ctx: &egui::Context, ui: &mut Ui, a: &CatalogAnime) -> HeroAction {
        self.request_img(ctx, a, false);
        self.request_img(ctx, a, true);
        let w = ui.available_width();
        let h = 270.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
        let painter = ui.painter_at(rect);
        if self.textures.contains_key(&(a.id, true)) {
            self.paint_image(ui, rect, a.id, true, 14, 0.2);
        } else {
            self.paint_image(ui, rect, a.id, false, 14, 0.2);
        }
        gradient(&painter, rect, black(235), black(120), black(120), black(235));
        painter.rect_stroke(rect, CornerRadius::same(14), Stroke::new(1.0, Color32::from_white_alpha(if resp.hovered() { 70 } else { 28 })), StrokeKind::Inside);

        let poster = Rect::from_min_size(rect.min + Vec2::new(22.0, 22.0), Vec2::new((h - 44.0) * 0.7, h - 44.0));
        self.paint_image(ui, poster, a.id, false, 10, 0.0);

        let tx = poster.max.x + 24.0;
        let block = Rect::from_min_max(Pos2::new(tx, rect.min.y + 22.0), Pos2::new(rect.max.x - 24.0, rect.max.y - 22.0));
        let mut act = HeroAction::None;
        let mut child = ui.new_child(UiBuilder::new().max_rect(block).layout(Layout::top_down(Align::Min)));
        child.spacing_mut().item_spacing.y = 8.0;
        child.label(RichText::new("MEILLEUR RÉSULTAT").size(12.0).strong().color(ACCENT_GOLD));
        child.label(RichText::new(a.display_title()).size(30.0).strong().color(Color32::WHITE));
        child.label(RichText::new(meta_line(a)).size(13.5).color(Color32::from_gray(205)));
        if !a.genres.is_empty() {
            child.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for g in &a.genres {
                    chip(ui, g);
                }
            });
        }
        if !a.description.is_empty() {
            child.label(RichText::new(truncate_chars(&a.description, 220)).size(14.0).color(Color32::from_gray(215)));
        }
        child.add_space(4.0);
        child.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if pill(ui, "Lecture", Pill::Light, true).clicked() {
                act = HeroAction::Play(a.clone(), 1);
            }
            if pill(ui, "Plus d'infos", Pill::Glass, false).clicked() {
                act = HeroAction::Details(a.clone());
            }
        });
        act
    }

    // ------------------------------------------------------------------ detail

    fn render_detail(
        &mut self,
        ctx: &egui::Context,
        ui: &mut Ui,
        anime: &CatalogAnime,
        watch_progress: &dyn Fn(&str) -> Option<f32>,
        out: &mut DiscoverOutput,
    ) -> f32 {
        self.request_img(ctx, anime, false);
        self.request_img(ctx, anime, true);
        let res = ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = ui.available_width();
            let height = (ui.ctx().content_rect().height() * 0.58).clamp(360.0, 520.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
            let painter = ui.painter_at(rect);
            if self.textures.contains_key(&(anime.id, true)) {
                self.paint_image(ui, rect, anime.id, true, 0, 0.2);
            } else {
                self.paint_image(ui, rect, anime.id, false, 0, 0.25);
            }
            gradient(&painter, rect, black(225), black(30), black(30), black(225));
            let fade = Rect::from_min_max(Pos2::new(rect.min.x, rect.max.y - height * 0.5), rect.max);
            gradient(&painter, fade, Color32::TRANSPARENT, Color32::TRANSPARENT, BG_DEEP, BG_DEEP);

            let block = Rect::from_min_max(
                Pos2::new(rect.min.x + PAD, rect.min.y + height * 0.22),
                Pos2::new(rect.min.x + PAD + (width * 0.52).clamp(340.0, 680.0), rect.max.y - 30.0),
            );
            let mut child = ui.new_child(UiBuilder::new().max_rect(block).layout(Layout::bottom_up(Align::Min)));
            child.spacing_mut().item_spacing.y = 10.0;
            let next_ep = (1..=anime.available_episodes().max(1))
                .find(|e| watch_progress(&media_key(anime.id, *e)).is_none_or(|f| f < 0.9))
                .unwrap_or(1);
            let started = watch_progress(&media_key(anime.id, next_ep)).is_some();
            child.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let label = if started { format!("Reprendre l'épisode {next_ep}") } else { format!("Lire l'épisode {next_ep}") };
                if pill(ui, &label, Pill::Light, true).clicked() {
                    out.play = Some((anime.clone(), next_ep));
                }
                if pill(ui, "Retour", Pill::Glass, false).clicked() {
                    self.detail = None;
                }
            });
            if !anime.description.is_empty() {
                child.label(RichText::new(truncate_chars(&anime.description, 420)).size(14.5).color(Color32::from_gray(215)));
            }
            if !anime.genres.is_empty() {
                child.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for g in &anime.genres {
                        chip(ui, g);
                    }
                });
            }
            child.label(RichText::new(meta_line(anime)).size(14.0).color(Color32::from_gray(205)));
            child.label(RichText::new(anime.display_title()).size(42.0).strong().color(Color32::WHITE));

            // episodes
            ui.add_space(6.0);
            egui::Frame::NONE.inner_margin(Margin::symmetric(PAD as i8, 0)).show(ui, |ui| {
                ui.label(RichText::new("Épisodes").size(22.0).strong().color(TEXT_MAIN));
                ui.add_space(12.0);
                let gap = 12.0;
                let avail = ui.available_width();
                let cols = (((avail + gap) / (300.0 + gap)).floor() as usize).max(1);
                let w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
                let total = anime.available_episodes().max(1);
                let eps: Vec<u32> = (1..=total).collect();
                for chunk in eps.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for &ep in chunk {
                            let frac = watch_progress(&media_key(anime.id, ep));
                            if self.episode_tile(ui, anime, ep, frac, Vec2::new(w, 76.0)).clicked() {
                                out.play = Some((anime.clone(), ep));
                            }
                        }
                    });
                    ui.add_space(gap);
                }
                ui.add_space(40.0);
            });
        });
        res.state.clamped_offset().y
    }

    fn episode_tile(&self, ui: &mut Ui, a: &CatalogAnime, ep: u32, frac: Option<f32>, size: Vec2) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = ui.painter();
        let hovered = resp.hovered();
        p.rect_filled(rect, CornerRadius::same(10), if hovered { Color32::from_rgb(38, 44, 66) } else { BG_PANEL });
        // faded poster slice as a thumbnail
        let thumb = Rect::from_min_size(rect.min, Vec2::new(size.y * 1.45, size.y));
        let xb = ((ep.wrapping_mul(2654435761) >> 8) % 100) as f32 / 100.0;
        self.paint_image_at(ui, thumb, a.id, true, 10, xb, 0.3);
        gradient(ui.painter(), thumb, black(110), black(110), black(110), black(110));
        let p = ui.painter();
        p.text(thumb.center(), Align2::CENTER_CENTER, format!("{ep}"), FontId::proportional(30.0), Color32::WHITE);
        let tx = thumb.max.x + 16.0;
        let done = frac.is_some_and(|f| f >= 0.9);
        p.text(
            Pos2::new(tx, rect.center().y - if frac.is_some() { 12.0 } else { 0.0 }),
            Align2::LEFT_CENTER,
            format!("Épisode {ep}"),
            FontId::proportional(16.0),
            TEXT_MAIN,
        );
        if let Some(f) = frac {
            if done {
                p.text(Pos2::new(tx, rect.center().y + 12.0), Align2::LEFT_CENTER, "Watched", FontId::proportional(12.5), ACCENT_GREEN);
            } else {
                let bar = Rect::from_min_size(Pos2::new(tx, rect.center().y + 10.0), Vec2::new(size.x - (tx - rect.min.x) - 56.0, 4.0));
                p.rect_filled(bar, CornerRadius::same(2), Color32::from_white_alpha(40));
                let mut d = bar;
                d.max.x = bar.min.x + bar.width() * f.clamp(0.0, 1.0);
                p.rect_filled(d, CornerRadius::same(2), ACCENT_SAKURA);
            }
        }
        // play button
        let c = Pos2::new(rect.max.x - 30.0, rect.center().y);
        p.circle_stroke(c, 15.0, Stroke::new(1.6, if hovered { Color32::WHITE } else { Color32::from_white_alpha(120) }));
        play_triangle(p, c + Vec2::new(1.0, 0.0), 12.0, if hovered { Color32::WHITE } else { Color32::from_white_alpha(160) });
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp
    }
}

enum HeroAction {
    None,
    Play(CatalogAnime, u32),
    Details(CatalogAnime),
}

#[derive(Default)]
struct NavAction {
    home: bool,
    search: bool,
    goto_player: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum CardKind {
    /// Home rows: poster only, info on hover.
    Plain,
    /// Search results: title always visible.
    Titled,
    /// "Continue watching": episode number + progress.
    Resume(u32, Option<f32>),
}

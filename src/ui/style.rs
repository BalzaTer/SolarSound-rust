//! Habillage egui calqué sur la version Python/PyQt6 de SolarSound :
//! thème (QSS → `Visuals`), polices Windows, curseurs, visualiseur solaire,
//! barre d'intensité et onglets.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use eframe::egui::{
    self, epaint, pos2, vec2, Color32, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect,
    Response, Rounding, Sense, Shape, Stroke, Ui,
};

use super::{
    ACCENT, ACCENT_DARK, BG, BG_LIST, BG_SECONDARY, BORDER, BORDER_BRIGHT, HIGHLIGHT_BG, TEXT,
    TEXT_MUTED,
};

/// Couleur de survol du bouton de lecture (`accent.lighter(115)` côté Qt).
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(255, 190, 77);

pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn light_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("light".into()))
}

pub fn bold(text: impl Into<String>, size: f32) -> egui::RichText {
    egui::RichText::new(text).font(bold_font(size))
}

/// Charge Segoe UI / Consolas depuis le dossier Fonts de Windows quand ils
/// existent (police de la version Python). Ailleurs, les polices egui par
/// défaut servent de repli, ce qui garde l'application utilisable.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let windows_dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let fonts_dir = windows_dir.join("Fonts");
    let load = |name: &str| std::fs::read(fonts_dir.join(name)).ok();

    if let Some(data) = load("segoeui.ttf") {
        fonts
            .font_data
            .insert("segoeui".to_owned(), FontData::from_owned(data));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.insert(0, "segoeui".to_owned());
        }
    }
    if let Some(data) = load("consola.ttf") {
        fonts
            .font_data
            .insert("consolas".to_owned(), FontData::from_owned(data));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
            list.insert(0, "consolas".to_owned());
        }
    }
    if let Some(data) = load("seguisym.ttf") {
        fonts
            .font_data
            .insert("seguisym".to_owned(), FontData::from_owned(data));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push("seguisym".to_owned());
            }
        }
    }

    let base = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    for (family, file, key) in [
        ("bold", "segoeuib.ttf", "segoeuib"),
        ("light", "segoeuil.ttf", "segoeuil"),
    ] {
        let mut list = base.clone();
        if let Some(data) = load(file) {
            fonts
                .font_data
                .insert(key.to_owned(), FontData::from_owned(data));
            list.insert(0, key.to_owned());
        }
        fonts.families.insert(FontFamily::Name(family.into()), list);
    }
    ctx.set_fonts(fonts);
}

/// Équivalent du `STYLESHEET` / `build_stylesheet` Python.
pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = None;
    visuals.panel_fill = BG;
    visuals.window_fill = BG_SECONDARY;
    visuals.window_stroke = Stroke::new(1.0, BORDER_BRIGHT);
    visuals.window_rounding = Rounding::same(8.0);
    visuals.menu_rounding = Rounding::same(6.0);
    visuals.extreme_bg_color = BG_LIST;
    visuals.faint_bg_color = BG_SECONDARY;
    visuals.code_bg_color = BG_SECONDARY;
    visuals.hyperlink_color = ACCENT;
    visuals.window_shadow = epaint::Shadow::NONE;
    visuals.popup_shadow = epaint::Shadow::NONE;
    visuals.handle_shape = egui::style::HandleShape::Circle;
    visuals.selection.bg_fill = HIGHLIGHT_BG;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.text_cursor.stroke = Stroke::new(1.5, ACCENT);

    let rounding = Rounding::same(6.0);
    let w = &mut visuals.widgets;
    w.noninteractive.bg_fill = BG;
    w.noninteractive.weak_bg_fill = BG;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.rounding = rounding;

    w.inactive.bg_fill = BG_SECONDARY;
    w.inactive.weak_bg_fill = BG_SECONDARY;
    w.inactive.bg_stroke = Stroke::new(1.0, BORDER_BRIGHT);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.rounding = rounding;

    w.hovered.bg_fill = BG_SECONDARY;
    w.hovered.weak_bg_fill = BG_SECONDARY;
    w.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    w.hovered.fg_stroke = Stroke::new(1.0, ACCENT);
    w.hovered.rounding = rounding;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = ACCENT;
    w.active.weak_bg_fill = ACCENT;
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(1.0, BG);
    w.active.rounding = rounding;
    w.active.expansion = 0.0;

    w.open.bg_fill = HIGHLIGHT_BG;
    w.open.weak_bg_fill = HIGHLIGHT_BG;
    w.open.bg_stroke = Stroke::new(1.0, ACCENT);
    w.open.fg_stroke = Stroke::new(1.0, ACCENT);
    w.open.rounding = rounding;
    ctx.set_visuals(visuals);

    ctx.style_mut(|style| {
        style.spacing.item_spacing = vec2(4.0, 6.0);
        style.spacing.button_padding = vec2(14.0, 6.0);
        style.spacing.interact_size = vec2(32.0, 28.0);
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating = false;
        style.spacing.scroll.handle_min_length = 20.0;
        style.spacing.menu_margin = egui::Margin::symmetric(4.0, 4.0);
        style.text_styles = [
            (egui::TextStyle::Small, FontId::proportional(11.0)),
            (egui::TextStyle::Body, FontId::proportional(13.0)),
            (egui::TextStyle::Button, FontId::proportional(13.0)),
            (egui::TextStyle::Heading, FontId::proportional(18.0)),
            (egui::TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
    });
}

/// Pré-multiplication « naïve » (en gamma) : celle de Qt. `Color32::from_rgba_unmultiplied`
/// pré-multiplie en espace linéaire, ce qui rend les faibles alphas bien trop vifs.
pub fn rgba(r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    let premultiply = |value: u8| (u16::from(value) * u16::from(alpha) / 255) as u8;
    Color32::from_rgba_premultiplied(premultiply(r), premultiply(g), premultiply(b), alpha)
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    rgba(color.r(), color.g(), color.b(), alpha)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Texte avec `letter-spacing` (egui n'en a pas nativement).
pub fn paint_spaced_text(
    painter: &egui::Painter,
    pos: Pos2,
    text: &str,
    font: &FontId,
    color: Color32,
    spacing: f32,
) -> f32 {
    let mut x = pos.x;
    for character in text.chars() {
        let galley = painter.layout_no_wrap(character.to_string(), font.clone(), color);
        let width = galley.size().x;
        painter.galley(pos2(x, pos.y), galley, color);
        x += width + spacing;
    }
    x - pos.x
}

pub fn spaced_text_size(ui: &Ui, text: &str, font: &FontId, spacing: f32) -> egui::Vec2 {
    let mut width = 0.0;
    let mut height = 0.0_f32;
    for character in text.chars() {
        let galley = ui
            .painter()
            .layout_no_wrap(character.to_string(), font.clone(), TEXT);
        width += galley.size().x + spacing;
        height = height.max(galley.size().y);
    }
    vec2(width, height)
}

pub fn spaced_label(
    ui: &mut Ui,
    text: &str,
    font: FontId,
    color: Color32,
    spacing: f32,
) -> Response {
    let size = spaced_text_size(ui, text, &font, spacing);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    paint_spaced_text(ui.painter(), rect.min, text, &font, color, spacing);
    response
}

/// Équivalent d'un `QGroupBox` : cadre arrondi dont le titre (accent, gras,
/// espacé) est posé sur la bordure supérieure.
pub fn group_box<R>(
    ui: &mut Ui,
    title: &str,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let title_font = bold_font(12.0);
    ui.add_space(8.0);
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let frame = egui::Frame::none()
        .stroke(Stroke::new(1.0, BORDER))
        .rounding(8.0)
        .inner_margin(egui::Margin {
            left: 10.0,
            right: 10.0,
            top: 14.0,
            bottom: 8.0,
        });
    let response = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        add_contents(ui)
    });
    let painter = ui.painter();
    let text_width: f32 = title
        .chars()
        .map(|character| {
            painter
                .layout_no_wrap(character.to_string(), title_font.clone(), ACCENT)
                .size()
                .x
                + 1.0
        })
        .sum();
    let label_rect =
        Rect::from_min_size(pos2(left + 10.0, top - 9.0), vec2(text_width + 12.0, 18.0));
    painter.rect_filled(label_rect, 0.0, BG);
    paint_spaced_text(
        painter,
        pos2(left + 16.0, top - 9.0),
        title,
        &title_font,
        ACCENT,
        1.0,
    );
    response
}

/// Curseur horizontal Qt : rainure de 4 px, remplissage jusqu'à la poignée,
/// poignée ronde de 14 px bordée de la couleur de fond.
pub fn slider_h(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    width: f32,
    color: Color32,
    groove_height: f32,
) -> Response {
    let enabled = ui.is_enabled();
    let color = if enabled { color } else { BORDER_BRIGHT };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click_and_drag());
    let (min, max) = (*range.start(), *range.end());
    let radius = if enabled && (response.hovered() || response.dragged()) {
        8.0
    } else {
        7.0
    };
    let travel_left = rect.left() + 7.0;
    let travel_right = (rect.right() - 7.0).max(travel_left + 1.0);
    if let Some(pointer) = response.interact_pointer_pos() {
        if response.is_pointer_button_down_on() || response.clicked() {
            let ratio = ((pointer.x - travel_left) / (travel_right - travel_left)).clamp(0.0, 1.0);
            let new_value = min + ratio * (max - min);
            if (new_value - *value).abs() > f32::EPSILON {
                *value = new_value;
                response.mark_changed();
            }
        }
    }
    let ratio = if (max - min).abs() < f32::EPSILON {
        0.0
    } else {
        ((*value - min) / (max - min)).clamp(0.0, 1.0)
    };
    let handle_x = travel_left + ratio * (travel_right - travel_left);
    let painter = ui.painter();
    let groove = Rect::from_center_size(rect.center(), vec2(rect.width(), groove_height));
    painter.rect_filled(groove, groove_height * 0.5, BG_SECONDARY);
    let filled = Rect::from_min_max(groove.min, pos2(handle_x, groove.bottom()));
    painter.rect_filled(filled, groove_height * 0.5, color);
    painter.circle_filled(pos2(handle_x, rect.center().y), radius, BG);
    painter.circle_filled(pos2(handle_x, rect.center().y), radius - 2.0, color);
    if enabled && (response.hovered() || response.dragged()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Curseur vertical Qt. Comme dans l'original, la zone « sub-page » colorée est
/// celle située AU-DESSUS de la poignée.
pub fn slider_v(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    height: f32,
    color: Color32,
) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(22.0, height), Sense::click_and_drag());
    let (min, max) = (*range.start(), *range.end());
    let travel_top = rect.top() + 7.0;
    let travel_bottom = (rect.bottom() - 7.0).max(travel_top + 1.0);
    if let Some(pointer) = response.interact_pointer_pos() {
        if response.is_pointer_button_down_on() || response.clicked() {
            let ratio =
                1.0 - ((pointer.y - travel_top) / (travel_bottom - travel_top)).clamp(0.0, 1.0);
            let new_value = min + ratio * (max - min);
            if (new_value - *value).abs() > f32::EPSILON {
                *value = new_value;
                response.mark_changed();
            }
        }
    }
    let ratio = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let handle_y = travel_bottom - ratio * (travel_bottom - travel_top);
    let painter = ui.painter();
    let groove = Rect::from_center_size(rect.center(), vec2(4.0, rect.height()));
    painter.rect_filled(groove, 2.0, BG_SECONDARY);
    painter.rect_filled(
        Rect::from_min_max(groove.min, pos2(groove.right(), handle_y)),
        2.0,
        color,
    );
    painter.circle_filled(pos2(rect.center().x, handle_y), 7.0, BG);
    painter.circle_filled(pos2(rect.center().x, handle_y), 5.0, color);
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Case à cocher Qt : 16 px, bordée, remplie d'accent une fois cochée.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    checkbox_with_font(ui, checked, label, FontId::proportional(13.0))
}

pub fn checkbox_with_font(ui: &mut Ui, checked: &mut bool, label: &str, font: FontId) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, TEXT);
    let size = vec2(16.0 + 8.0 + galley.size().x, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    let box_rect = Rect::from_min_size(pos2(rect.left(), rect.center().y - 8.0), vec2(16.0, 16.0));
    let painter = ui.painter();
    let border = if response.hovered() || *checked {
        ACCENT
    } else {
        BORDER_BRIGHT
    };
    painter.rect_filled(box_rect, 3.0, if *checked { ACCENT } else { BG_SECONDARY });
    painter.rect_stroke(box_rect, 3.0, Stroke::new(1.0, border));
    painter.galley(
        pos2(
            box_rect.right() + 8.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        TEXT,
    );
    response
}

/// Bouton rond ou arrondi (transport). Renvoie la réponse, le rectangle et
/// l'état « survolé/pressé » ; l'icône est peinte par l'appelant.
#[allow(clippy::too_many_arguments)]
pub fn round_button(
    ui: &mut Ui,
    size: egui::Vec2,
    rounding: f32,
    fill: Color32,
    hover_fill: Color32,
    stroke: Color32,
    hover_stroke: Color32,
    enabled: bool,
) -> (Response, Rect, bool) {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let active = enabled && (response.hovered() || response.is_pointer_button_down_on());
    let (fill, stroke) = if !enabled {
        (BG, BG_SECONDARY)
    } else if active {
        (hover_fill, hover_stroke)
    } else {
        (fill, stroke)
    };
    ui.painter().rect_filled(rect, rounding, fill);
    ui.painter()
        .rect_stroke(rect, rounding, Stroke::new(1.0, stroke));
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (response, rect, active)
}

// ───────────────────────── Visualiseur « Solar Flow » ─────────────────────────

const COL_FLARE: Color32 = Color32::from_rgb(0xe8, 0xd5, 0xa0);

fn rounded_rect_outline(rect: Rect, radius: f32, steps: usize) -> Vec<Pos2> {
    let radius = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let corners = [
        (pos2(rect.right() - radius, rect.top() + radius), -90.0_f32),
        (pos2(rect.right() - radius, rect.bottom() - radius), 0.0),
        (pos2(rect.left() + radius, rect.bottom() - radius), 90.0),
        (pos2(rect.left() + radius, rect.top() + radius), 180.0),
    ];
    let mut points = Vec::with_capacity(corners.len() * (steps + 1));
    for (center, start) in corners {
        for step in 0..=steps {
            let angle = (start + 90.0 * step as f32 / steps as f32).to_radians();
            points.push(center + vec2(angle.cos(), angle.sin()) * radius);
        }
    }
    points
}

fn smooth_curve(points: &[Pos2]) -> Vec<Pos2> {
    const SAMPLES: usize = 4;
    let mut out = vec![points[0]];
    let mut current = points[0];
    for index in 1..points.len() - 1 {
        let control = points[index];
        let next = points[index + 1];
        let mid = pos2((control.x + next.x) * 0.5, (control.y + next.y) * 0.5);
        for sample in 1..=SAMPLES {
            let t = sample as f32 / SAMPLES as f32;
            let u = 1.0 - t;
            out.push(pos2(
                u * u * current.x + 2.0 * u * t * control.x + t * t * mid.x,
                u * u * current.y + 2.0 * u * t * control.y + t * t * mid.y,
            ));
        }
        current = mid;
    }
    out.push(points[points.len() - 1]);
    out
}

/// Peint le bandeau d'animation (port de `SolarVisualizer.paintEvent`).
/// `levels` : valeurs 0.0‒1.0 par bande (vide ⇒ onde de « respiration »).
pub fn paint_visualizer(ui: &Ui, rect: Rect, levels: &[f32], phase: f32, enabled: bool) {
    let painter = ui.painter();
    let (w, h) = (rect.width(), rect.height());
    if w <= 4.0 || h <= 4.0 {
        return;
    }
    let radius = (h * 0.5).max(22.0);

    // Lueur diffuse (QGraphicsDropShadowEffect, flou 30).
    for layer in 0..10 {
        let grow = (10 - layer) as f32 * 2.8;
        painter.rect_filled(rect.expand(grow), radius + grow, rgba(245, 166, 35, 6));
    }
    painter.rect_filled(rect, radius, with_alpha(BG_SECONDARY, 140));

    if !enabled {
        let y = rect.top() + h * 0.62;
        painter.extend(Shape::dashed_line(
            &[pos2(rect.left() + 6.0, y), pos2(rect.right() - 6.0, y)],
            Stroke::new(1.2, TEXT_MUTED),
            4.0,
            3.0,
        ));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Animation désactivée",
            FontId::proportional(13.0),
            TEXT_MUTED,
        );
        return;
    }

    let mid_y = rect.top() + h * 0.60;
    let count = levels.len().max(2);
    let bass = if levels.is_empty() {
        0.0
    } else {
        levels.iter().take(6).sum::<f32>() / levels.iter().take(6).count() as f32
    };
    let active = levels.iter().copied().fold(0.0_f32, f32::max);

    // Halo radial qui respire avec les basses, limité à la capsule.
    let halo_alpha = 26.0 + 90.0 * bass.min(1.0);
    let halo_center = pos2(rect.center().x, mid_y);
    let halo_radius = w * 0.55;
    let outline = rounded_rect_outline(rect, radius, 12);
    let rings = 10;
    let mut mesh = epaint::Mesh::default();
    for ring in 0..=rings {
        let scale = 1.0 - ring as f32 / rings as f32;
        for point in &outline {
            let position = rect.center() + (*point - rect.center()) * scale;
            let distance = (position - halo_center).length();
            let alpha = (halo_alpha * (1.0 - distance / halo_radius)).clamp(0.0, 255.0) as u8;
            mesh.colored_vertex(position, rgba(245, 166, 35, alpha));
        }
    }
    let n = outline.len() as u32;
    for ring in 0..rings as u32 {
        for index in 0..n {
            let next = (index + 1) % n;
            let a = ring * n + index;
            let b = ring * n + next;
            let c = (ring + 1) * n + index;
            let d = (ring + 1) * n + next;
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    painter.add(Shape::mesh(mesh));

    // Onde.
    let amplitude = h * 0.4 - 3.0;
    let idle: Vec<f32> = (0..count)
        .map(|index| {
            0.05 + 0.035
                * (index as f32 / (count - 1) as f32 * 3.0 * std::f32::consts::PI + phase).sin()
        })
        .collect();
    let values: &[f32] = if active > 0.03 && levels.len() >= 2 {
        levels
    } else {
        &idle
    };
    let top_points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(index, level)| {
            let x = rect.left() + 6.0 + (w - 12.0) * index as f32 / (values.len() - 1) as f32;
            pos2(x, mid_y - level * amplitude)
        })
        .collect();
    let bottom_points: Vec<Pos2> = top_points
        .iter()
        .zip(values)
        .map(|(point, level)| pos2(point.x, mid_y + level * amplitude * 0.65))
        .collect();
    let top_curve = smooth_curve(&top_points);
    let bottom_curve = smooth_curve(&bottom_points);

    let gradient_top = mid_y - amplitude;
    let gradient_bottom = mid_y + amplitude * 0.5;
    let gradient = |y: f32| -> Color32 {
        let t = ((y - gradient_top) / (gradient_bottom - gradient_top)).clamp(0.0, 1.0);
        let (color, alpha) = if t < 0.55 {
            let k = t / 0.55;
            (
                lerp_color(COL_FLARE, ACCENT, k),
                215.0 + (190.0 - 215.0) * k,
            )
        } else {
            let k = (t - 0.55) / 0.45;
            (
                lerp_color(ACCENT, ACCENT_DARK, k),
                190.0 + (150.0 - 190.0) * k,
            )
        };
        with_alpha(color, alpha as u8)
    };
    let rows = 6;
    let mut fill = epaint::Mesh::default();
    for (top, bottom) in top_curve.iter().zip(&bottom_curve) {
        for row in 0..=rows {
            let y = top.y + (bottom.y - top.y) * row as f32 / rows as f32;
            fill.colored_vertex(pos2(top.x, y), gradient(y));
        }
    }
    let stride = (rows + 1) as u32;
    for column in 0..(top_curve.len() as u32 - 1) {
        for row in 0..rows as u32 {
            let a = column * stride + row;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            fill.add_triangle(a, b, c);
            fill.add_triangle(b, d, c);
        }
    }
    painter.add(Shape::mesh(fill));
    painter.add(Shape::line(top_curve, Stroke::new(1.6, COL_FLARE)));
    painter.add(Shape::line(bottom_curve, Stroke::new(1.2, ACCENT_DARK)));
}

// ───────────────────────── Barres de progression ─────────────────────────

/// Barre « classique » : curseur Qt de 4 px.
pub fn paint_classic_progress(ui: &Ui, rect: Rect, progress: f32) {
    let painter = ui.painter();
    let groove = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    painter.rect_filled(groove, 2.0, BG_SECONDARY);
    let travel_left = rect.left() + 7.0;
    let travel_right = (rect.right() - 7.0).max(travel_left + 1.0);
    let handle_x = travel_left + progress.clamp(0.0, 1.0) * (travel_right - travel_left);
    painter.rect_filled(
        Rect::from_min_max(groove.min, pos2(handle_x, groove.bottom())),
        2.0,
        ACCENT,
    );
    painter.circle_filled(pos2(handle_x, rect.center().y), 7.0, BG);
    painter.circle_filled(pos2(handle_x, rect.center().y), 5.0, ACCENT);
}

/// Barre « intensité » (capsules). Sans niveaux calculés, on dessine des points.
pub fn paint_intensity_progress(
    ui: &Ui,
    rect: Rect,
    progress: f32,
    levels: &[f32],
    centered: bool,
) {
    let painter = ui.painter();
    let gap = 2.0;
    // Largeur minimale d'une barre : au-delà, on regroupe les niveaux pour
    // que la forme d'onde tienne toujours dans le rectangle.
    let min_bar_width = 2.0;
    let max_bars = (((rect.width() + gap) / (min_bar_width + gap)) as usize).max(1);
    let fitted: Vec<f32> = if levels.len() > max_bars {
        (0..max_bars)
            .map(|bar| {
                let start = bar * levels.len() / max_bars;
                let end = ((bar + 1) * levels.len() / max_bars).clamp(start + 1, levels.len());
                levels[start..end].iter().sum::<f32>() / (end - start) as f32
            })
            .collect()
    } else {
        levels.to_vec()
    };
    let levels = fitted.as_slice();
    let count = if levels.is_empty() {
        ((rect.width() / 4.0) as usize).max(1)
    } else {
        levels.len()
    };
    let bar_width = ((rect.width() - gap * (count as f32 - 1.0)) / count as f32).max(1.0);
    let played_until = rect.left() + progress.clamp(0.0, 1.0) * rect.width();
    for index in 0..count {
        let level = levels.get(index).copied().unwrap_or(0.0).clamp(0.08, 1.0);
        let x = rect.left() + index as f32 * (bar_width + gap);
        let bar_height = if levels.is_empty() {
            2.0
        } else {
            (level * (rect.height() - 4.0)).max(2.0)
        };
        let y = if centered {
            rect.top() + (rect.height() - bar_height) * 0.5
        } else {
            rect.bottom() - bar_height
        };
        let color = if x + bar_width * 0.5 <= played_until {
            ACCENT
        } else {
            BORDER
        };
        painter.rect_filled(
            Rect::from_min_size(pos2(x, y), vec2(bar_width, bar_height)),
            bar_width * 0.5,
            color,
        );
    }
}

// ───────────────────────── Onglets (QTabBar) ─────────────────────────

/// Dessine un onglet ; renvoie la réponse et son rectangle.
pub fn paint_tab(
    ui: &mut Ui,
    label: &str,
    icon: Option<egui::Image<'static>>,
    selected: bool,
) -> Response {
    let font = FontId::proportional(13.0);
    let color = if selected { ACCENT } else { TEXT_MUTED };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let icon_size = 18.0;
    let width = 16.0 * 2.0 + 2.0 + icon_size + 8.0 + galley.size().x;
    let height = 36.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let hovered = response.hovered() && !selected;
    let fill = if selected {
        BG
    } else if hovered {
        BG_SECONDARY
    } else {
        BG_LIST
    };
    let text_color = if selected {
        ACCENT
    } else if hovered {
        TEXT
    } else {
        TEXT_MUTED
    };
    let rounding = Rounding {
        nw: 6.0,
        ne: 6.0,
        sw: 0.0,
        se: 0.0,
    };
    let painter = ui.painter();
    painter.rect_filled(rect, rounding, fill);
    painter.rect_stroke(rect, rounding, Stroke::new(1.0, BORDER));
    let icon_rect = Rect::from_min_size(
        pos2(rect.left() + 17.0, rect.center().y - icon_size * 0.5),
        vec2(icon_size, icon_size),
    );
    if let Some(image) = icon {
        let tint = if selected {
            ACCENT
        } else {
            ACCENT.gamma_multiply(0.55)
        };
        image.tint(tint).paint_at(ui, icon_rect);
    }
    ui.painter().galley(
        pos2(
            icon_rect.right() + 8.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.0), text_color),
        text_color,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

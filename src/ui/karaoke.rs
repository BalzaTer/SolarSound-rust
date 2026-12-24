//! Mode karaoké plein écran : paroles en « roulette » sur un décor animé au
//! rythme de la musique (soleil, vagues, lucioles et leurs reflets).
//! Toutes les couleurs viennent du thème courant.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke};
use serde::{Deserialize, Serialize};
use solarsound::lyrics::{LyricLine, Lyrics};
use solarsound::player::PlaybackState;

use super::{accent, accent_dark, bg, bg_secondary, text_primary, SolarSoundApp};

/// Angle entre deux lignes sur le cylindre de la roulette (radians).
const STEP: f32 = 0.42;
/// Taille à laquelle le texte est mis en page ; il est ensuite mis à l'échelle
/// sur ses sommets, donc sans à-coups.
const FONT_SIZE: f32 = 96.0;
/// Taille du texte à l'écran en 1080p, au réglage 100 %.
const TEXT_PIXELS: f32 = 84.0;

/// Réglages de l'animation, enregistrés avec la session. Les valeurs sont des
/// multiplicateurs (1.0 = 100 %).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Config {
    pub text_size: f32,
    /// Taille des lignes avant et après, par rapport à la ligne en cours.
    pub other_size: f32,
    pub veil: f32,
    pub roll_speed: f32,
    pub flash: f32,
    pub reaction: f32,
    pub sun: f32,
    pub fireflies: u32,
    pub firefly_light: f32,
    pub waves: f32,
    pub reflections: f32,
    pub ripples: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            text_size: 1.0,
            other_size: 0.65,
            veil: 1.0,
            roll_speed: 1.0,
            flash: 0.25,
            reaction: 0.7,
            sun: 0.7,
            fireflies: 45,
            firefly_light: 0.7,
            waves: 1.0,
            reflections: 0.7,
            ripples: true,
        }
    }
}

impl Config {
    pub(super) fn from_session(value: &serde_json::Value) -> Self {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }
}

/// Les réglages, communs à l'onglet Paramètres et au panneau du plein écran.
/// Renvoie `true` si quelque chose a changé.
pub(super) fn settings_controls(ui: &mut egui::Ui, config: &mut Config) -> bool {
    let before = *config;
    // Rail des curseurs visible quel que soit le thème.
    let visuals = ui.visuals_mut();
    visuals.widgets.inactive.bg_fill = alpha(text_primary(), 0.25);
    visuals.selection.bg_fill = accent();
    visuals.slider_trailing_fill = true;
    egui::Grid::new("karaoke-settings")
        .num_columns(2)
        .spacing(vec2(16.0, 8.0))
        .show(ui, |ui| {
            let mut percent = |label: &str, value: &mut f32, min: f32, max: f32| {
                ui.label(label);
                let mut shown = (*value * 100.0).round();
                let slider = egui::Slider::new(&mut shown, min..=max)
                    .step_by(5.0)
                    .suffix(" %");
                if ui.add(slider).changed() {
                    *value = shown / 100.0;
                }
                ui.end_row();
            };
            percent("Taille du texte", &mut config.text_size, 60.0, 180.0);
            percent(
                "Taille des autres lignes",
                &mut config.other_size,
                30.0,
                100.0,
            );
            percent("Fond derrière le texte", &mut config.veil, 0.0, 130.0);
            percent(
                "Vitesse de la roulette",
                &mut config.roll_speed,
                50.0,
                200.0,
            );
            percent("Flashs sur les temps forts", &mut config.flash, 0.0, 100.0);
            percent("Réaction à la musique", &mut config.reaction, 0.0, 150.0);
            percent("Éclat du soleil", &mut config.sun, 0.0, 150.0);
            percent("Éclat des lucioles", &mut config.firefly_light, 0.0, 150.0);
            percent("Hauteur des vagues", &mut config.waves, 0.0, 200.0);
            percent("Reflets", &mut config.reflections, 0.0, 150.0);
            ui.label("Nombre de lucioles");
            ui.add(egui::Slider::new(&mut config.fireflies, 0..=120));
            ui.end_row();
            ui.label("Ronds dans l'eau");
            ui.checkbox(&mut config.ripples, "");
            ui.end_row();
        });
    if ui.button("Réglages par défaut").clicked() {
        *config = Config::default();
    }
    *config != before
}

#[derive(Default)]
pub(super) struct Karaoke {
    pub(super) open: bool,
    pub(super) config: Config,
    show_settings: bool,
    /// Temps fort adouci : monte et descend progressivement.
    pulse: f32,
    /// Échap vient de fermer le karaoké : ses répétitions ne doivent pas
    /// atteindre le raccourci « Arrêt » tant que la touche reste enfoncée.
    swallow_escape: bool,
    /// Position de la roulette, en lignes, et sa vitesse.
    roll: f32,
    speed: f32,
    updated: Option<Instant>,
    /// Dernière position reçue du lecteur, pour l'avancer entre deux nouvelles.
    anchor: Option<(Duration, Instant)>,
    time: f32,
    bass: f32,
    bass_average: f32,
    beat: f32,
    /// Âge des ronds dans l'eau (secondes) et leur position horizontale (0‒1).
    ripples: Vec<(f32, f32)>,
}

impl Karaoke {
    pub(super) fn new(saved: &serde_json::Value) -> Self {
        Self {
            config: Config::from_session(saved),
            ..Self::default()
        }
    }

    fn set_open(&mut self, context: &egui::Context, open: bool) {
        self.open = open;
        self.show_settings = false;
        self.updated = None;
        self.anchor = None;
        self.ripples.clear();
        context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(open));
    }

    /// Avance les animations de `dt` secondes vers la ligne `target`.
    fn advance(&mut self, dt: f32, target: f32, levels: &[f32]) {
        self.time += dt;
        // Après un grand saut dans le morceau, inutile de tout faire défiler.
        if (target - self.roll).abs() > 6.0 {
            self.roll = target - 3.0 * (target - self.roll).signum();
            self.speed = 0.0;
        }
        // Ressort peu amorti : la roulette part vite, dépasse un peu, revient.
        let speed = self.config.roll_speed.clamp(0.5, 2.0);
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            self.speed +=
                ((target - self.roll) * 110.0 * speed * speed - self.speed * 13.0 * speed) * h;
            self.roll += self.speed * h;
            left -= h;
        }

        let low = levels.len().min(6);
        let bass = levels.iter().take(low).sum::<f32>() / low.max(1) as f32;
        self.bass_average += (bass - self.bass_average) * (dt * 2.0).min(1.0);
        // Temps fort : les graves dépassent nettement leur moyenne récente.
        if bass > 0.18 && bass > self.bass_average * 1.18 && self.beat < 0.45 {
            self.beat = 1.0;
            let seed = (self.time * 7.31).fract();
            self.ripples.push((0.0, 0.1 + 0.8 * seed));
        }
        self.beat = (self.beat - dt * 2.8).max(0.0);
        self.bass += (bass - self.bass) * (dt * 6.0).min(1.0);
        self.pulse += (self.beat - self.pulse) * (dt * 7.0).min(1.0);
        for ripple in &mut self.ripples {
            ripple.0 += dt;
        }
        self.ripples.retain(|ripple| ripple.0 < 2.2);
    }
}

// ───────────────────────── Couleurs ─────────────────────────

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

fn alpha(color: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (a.clamp(0.0, 1.0) * 255.0) as u8,
    )
}

fn luminance(color: Color32) -> f32 {
    let linear = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// Rapproche `color` du blanc ou du noir jusqu'à être lisible sur `back`.
fn readable(color: Color32, back: Color32, minimum: f32) -> Color32 {
    let end = if contrast(Color32::WHITE, back) > contrast(Color32::BLACK, back) {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    (0..=10)
        .map(|step| mix(color, end, step as f32 / 10.0))
        .find(|candidate| contrast(*candidate, back) >= minimum)
        .unwrap_or(end)
}

// ───────────────────────── Décor ─────────────────────────

/// Tache de lumière à bords fondus (ellipse).
fn glow(painter: &Painter, center: Pos2, radius: egui::Vec2, color: Color32, strength: f32) {
    const SIDES: u32 = 28;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, alpha(color, strength));
    // Anneau intermédiaire : décroissance plus douce qu'un simple cône.
    for (scale, a) in [(0.45, strength * 0.4), (1.0, 0.0)] {
        for side in 0..SIDES {
            let angle = TAU * side as f32 / SIDES as f32;
            mesh.colored_vertex(
                center + vec2(angle.cos() * radius.x, angle.sin() * radius.y) * scale,
                alpha(color, a),
            );
        }
    }
    for side in 0..SIDES {
        let next = (side + 1) % SIDES;
        mesh.add_triangle(0, 1 + side, 1 + next);
        mesh.add_triangle(1 + side, 1 + SIDES + side, 1 + next);
        mesh.add_triangle(1 + next, 1 + SIDES + side, 1 + SIDES + next);
    }
    painter.add(Shape::mesh(mesh));
}

fn gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

/// Bande assombrie (ou éclaircie) sur toute la largeur, à bords fondus, qui
/// couvre toutes les lignes de la roulette.
fn veil_band(painter: &Painter, rect: Rect, color: Color32, strength: f32) {
    let y = |part: f32| rect.top() + rect.height() * part;
    let strip = |from: f32, to: f32, top: f32, bottom: f32| {
        gradient(
            painter,
            Rect::from_min_max(pos2(rect.left(), y(from)), pos2(rect.right(), y(to))),
            alpha(color, top),
            alpha(color, bottom),
        );
    };
    let full = 0.72 * strength;
    strip(0.02, 0.18, 0.0, full);
    strip(0.18, 0.72, full, full);
    strip(0.72, 0.88, full, 0.0);
}

/// Valeur pseudo-aléatoire stable dans 0‒1.
fn random(index: usize, salt: f32) -> f32 {
    ((index as f32 * 12.9898 + salt).sin() * 43758.547).rem_euclid(1.0)
}

/// Niveau du spectre à l'abscisse `x` (0‒1), interpolé.
fn level_at(levels: &[f32], x: f32) -> f32 {
    if levels.is_empty() {
        return 0.0;
    }
    let at = x.clamp(0.0, 1.0) * (levels.len() - 1) as f32;
    let low = at.floor() as usize;
    let high = (low + 1).min(levels.len() - 1);
    levels[low] + (levels[high] - levels[low]) * (at - low as f32)
}

fn paint_scene(painter: &Painter, rect: Rect, state: &Karaoke, levels: &[f32]) {
    let (w, h) = (rect.width(), rect.height());
    let horizon = rect.top() + h * 0.68;
    let config = state.config;
    let time = state.time;
    let bass = state.bass * config.reaction;
    let beat = state.pulse * config.flash;
    let light = mix(accent(), text_primary(), 0.45);
    // Sur un thème clair, des lumières pleines satureraient tout l'écran.
    let soft = 1.0 - 0.5 * luminance(bg()).sqrt();

    let sky = Rect::from_min_max(rect.min, pos2(rect.right(), horizon));
    gradient(painter, sky, bg(), mix(bg_secondary(), accent_dark(), 0.3));
    let water = Rect::from_min_max(pos2(rect.left(), horizon), rect.max);
    gradient(
        painter,
        water,
        mix(bg_secondary(), accent_dark(), 0.3),
        bg(),
    );

    // Soleil posé sur l'horizon, qui bat avec les graves.
    let sun = pos2(rect.center().x, horizon);
    let size = h * (0.3 + 0.07 * bass + 0.05 * beat);
    glow(
        &painter.with_clip_rect(sky),
        sun,
        vec2(size * 1.7, size),
        accent(),
        (0.28 + 0.1 * bass + 0.2 * beat) * soft * config.sun,
    );
    glow(
        &painter.with_clip_rect(water),
        sun,
        vec2(size * 1.7, size * 0.55),
        accent(),
        (0.28 + 0.1 * bass + 0.2 * beat) * soft * config.sun,
    );

    // Vagues : la hauteur suit le spectre, comme l'animation solaire.
    let surface = painter.with_clip_rect(water);
    for layer in 0..4 {
        let depth = layer as f32 / 3.0;
        let base = horizon + (rect.bottom() - horizon) * (0.14 + 0.62 * depth);
        let color = mix(accent_dark(), accent(), 1.0 - depth);
        let mut mesh = Mesh::default();
        let mut crest = Vec::new();
        const COLUMNS: u32 = 120;
        for column in 0..=COLUMNS {
            let x = column as f32 / COLUMNS as f32;
            // Graves au centre, aigus sur les bords.
            let level = level_at(levels, (x - 0.5).abs() * 2.0) * config.reaction;
            let swell = (x * (5.0 + layer as f32 * 2.3) + time * (0.7 + depth)).sin() * 0.6
                + (x * 13.0 - time * 1.3 + layer as f32).sin() * 0.4;
            let y = base
                + (swell * h * (0.008 + 0.012 * depth) - level * h * (0.05 + 0.05 * depth))
                    * config.waves;
            let point = pos2(rect.left() + x * w, y);
            crest.push(point);
            mesh.colored_vertex(point, alpha(color, (0.2 + 0.12 * level) * soft));
            mesh.colored_vertex(pos2(point.x, y + h * 0.11), alpha(color, 0.0));
        }
        for column in 0..COLUMNS {
            let a = column * 2;
            mesh.add_triangle(a, a + 1, a + 2);
            mesh.add_triangle(a + 1, a + 3, a + 2);
        }
        surface.add(Shape::mesh(mesh));
        surface.add(Shape::line(crest, Stroke::new(1.4_f32, alpha(light, 0.3))));
    }

    // Ronds dans l'eau à chaque temps fort.
    for &(age, x) in state.ripples.iter().filter(|_| config.ripples) {
        let center = pos2(
            rect.left() + w * x,
            horizon + (rect.bottom() - horizon) * 0.5,
        );
        for ring in 0..2 {
            let radius = (age - ring as f32 * 0.22).max(0.0) * h * 0.13;
            let points = (0..48)
                .map(|i| {
                    let angle = TAU * i as f32 / 48.0;
                    center + vec2(angle.cos() * radius, angle.sin() * radius * 0.24)
                })
                .collect();
            surface.add(Shape::closed_line(
                points,
                Stroke::new(1.5_f32, alpha(light, 0.4 * (1.0 - age / 2.2))),
            ));
        }
    }

    // Lucioles et leurs reflets fondus.
    for index in 0..config.fireflies.min(120) as usize {
        let speed = 0.25 + random(index, 3.0) * 0.6;
        let phase = random(index, 5.0) * TAU;
        let x = (random(index, 1.0) + (time * speed * 0.12 + phase).sin() * 0.06).rem_euclid(1.0);
        let y = 0.05 + random(index, 2.0) * 0.56 + (time * speed * 0.5 + phase * 2.0).sin() * 0.03;
        let level = level_at(levels, random(index, 7.0)) * config.reaction;
        let point = pos2(rect.left() + x * w, rect.top() + y * h - level * h * 0.04);
        let twinkle = 0.35 + 0.35 * (time * speed * 2.0 + phase).sin().powi(2);
        let strength = ((twinkle + 0.25 * level + 0.2 * beat) * config.firefly_light).min(1.0);
        let radius =
            (h * 0.0022 + random(index, 4.0) * h * 0.003) * (1.0 + 0.5 * level + 0.3 * beat);
        glow(
            painter,
            point,
            vec2(radius, radius) * 7.0,
            accent(),
            strength * 0.55,
        );
        painter.circle_filled(point, radius * 0.8, alpha(light, strength));

        let depth = (horizon - point.y).max(0.0);
        let sway = (time * 1.7 + phase).sin() * radius * 2.0;
        let mirror = pos2(point.x + sway, horizon + depth * 0.45);
        glow(
            &surface,
            mirror,
            vec2(radius * 4.0, radius * 7.0),
            accent(),
            (strength * 0.3 * config.reflections).min(1.0),
        );
    }
}

// ───────────────────────── Texte ─────────────────────────

fn layout(painter: &Painter, text: &str, wrap: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        super::style::bold_font(FONT_SIZE),
        Color32::WHITE,
        wrap,
    );
    job.halign = egui::Align::Center;
    painter.layout_job(job)
}

/// Dessine une ligne centrée en `center`, mise à l'échelle par `scale`.
/// `fill` (0‒1) est la part déjà chantée.
#[allow(clippy::too_many_arguments)]
fn paint_line(
    painter: &Painter,
    text: &str,
    center: Pos2,
    scale: egui::Vec2,
    wrap: f32,
    opacity: f32,
    fill: Option<f32>,
    colors: (Color32, Color32, Color32),
) {
    let (pending, sung, outline) = colors;
    let galley = layout(painter, text, wrap / scale.x);
    let texture = painter.ctx().fonts(|fonts| fonts.font_image_size());
    let uv_scale = vec2(1.0 / texture[0] as f32, 1.0 / texture[1] as f32);
    let middle = galley.rect.center().to_vec2();
    let place = |p: Pos2| center + (p.to_vec2() - middle) * scale;

    let total: f32 = galley.rows.iter().map(|row| row.rect.width()).sum();
    let mut remaining = fill.unwrap_or(0.0) * total;
    for row in &galley.rows {
        let mesh = |color: Color32, offset: egui::Vec2| {
            let mut mesh = row.visuals.mesh.clone();
            for vertex in &mut mesh.vertices {
                vertex.pos = place(vertex.pos) + offset;
                vertex.uv = pos2(vertex.uv.x * uv_scale.x, vertex.uv.y * uv_scale.y);
                vertex.color = color;
            }
            Shape::mesh(mesh)
        };
        // Contour doux : le texte reste lisible sur les lumières.
        let edge = (FONT_SIZE * scale.x * 0.035).max(1.5);
        for offset in [
            vec2(-edge, 0.0),
            vec2(edge, 0.0),
            vec2(0.0, -edge),
            vec2(0.0, edge * 1.4),
        ] {
            painter.add(mesh(alpha(outline, opacity * 0.45), offset));
        }
        painter.add(mesh(alpha(pending, opacity), egui::Vec2::ZERO));
        let width = row.rect.width();
        let done = remaining.clamp(0.0, width);
        remaining -= done;
        if fill.is_some() && done > 0.0 {
            let area = Rect::from_min_max(
                place(row.rect.left_top()) - vec2(4.0, 8.0),
                place(pos2(row.rect.left() + done, row.rect.bottom())) + vec2(0.0, 8.0),
            );
            painter
                .with_clip_rect(area.intersect(painter.clip_rect()))
                .add(mesh(alpha(sung, opacity), egui::Vec2::ZERO));
        }
    }
}

/// Part chantée d'une ligne. Le format LRC ne date que les lignes : on estime
/// la durée chantée d'après la longueur, sans dépasser la ligne suivante.
fn sung_part(lines: &[LyricLine], index: usize, position: Duration) -> f32 {
    let line = &lines[index];
    let estimate = 1.0 + line.text.chars().count() as f32 * 0.11;
    let gap = lines.get(index + 1).map_or(estimate, |next| {
        next.start.saturating_sub(line.start).as_secs_f32() * 0.92
    });
    let duration = estimate.min(gap).max(0.3);
    (position.saturating_sub(line.start).as_secs_f32() / duration).clamp(0.0, 1.0)
}

/// Position à plat de la roulette, en pixels, pour un index fractionnaire
/// (hors de la liste, on prolonge avec le pas `step`).
fn flat_position(centers: &[f32], at: f32, step: f32) -> f32 {
    let Some(&end) = centers.last() else {
        return 0.0;
    };
    let last = (centers.len() - 1) as f32;
    if at <= 0.0 {
        at * step
    } else if at >= last {
        end + (at - last) * step
    } else {
        let low = at.floor() as usize;
        centers[low] + (centers[low + 1] - centers[low]) * (at - low as f32)
    }
}

// ───────────────────────── Écran ─────────────────────────

impl SolarSoundApp {
    pub(super) fn set_karaoke_config(&mut self, config: Config) {
        self.karaoke.config = config;
        if let Ok(value) = serde_json::to_value(config) {
            self.session.karaoke_config = value;
            self.mark_session_dirty();
        }
    }

    pub(super) fn open_karaoke(&mut self, context: &egui::Context) {
        self.karaoke.set_open(context, true);
    }

    /// À appeler avant les raccourcis : Échap ferme le karaoké et n'arrête pas
    /// la musique.
    pub(super) fn handle_karaoke_escape(&mut self, context: &egui::Context) {
        if !self.karaoke.open && !self.karaoke.swallow_escape {
            return;
        }
        let (pressed, down) = context.input_mut(|input| {
            let pressed = input.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            (pressed, input.key_down(egui::Key::Escape))
        });
        if pressed && self.karaoke.open {
            self.karaoke.set_open(context, false);
        }
        self.karaoke.swallow_escape = (pressed || self.karaoke.swallow_escape) && down;
    }

    pub(super) fn draw_karaoke(&mut self, context: &egui::Context) {
        self.refresh_lyrics();
        self.update_visual_levels();

        let now = Instant::now();
        let dt = self
            .karaoke
            .updated
            .map_or(0.0, |last| (now - last).as_secs_f32().min(0.1));
        self.karaoke.updated = Some(now);

        // Position lissée entre deux nouvelles du lecteur.
        let anchor = match self.karaoke.anchor {
            Some((position, at)) if position == self.position => (position, at),
            _ => (self.position, now),
        };
        self.karaoke.anchor = Some(anchor);
        let position = if self.playback_state == PlaybackState::Playing {
            anchor.0 + anchor.1.elapsed().min(Duration::from_millis(250))
        } else {
            self.position
        };

        let title = self
            .current_index
            .or(self.selected_index)
            .and_then(|index| self.playlist.get(index))
            .map(|path| self.display_track_title(path))
            .unwrap_or_else(|| "SolarSound".to_owned());
        let playing = self.current_index.is_some() && self.playback_state != PlaybackState::Stopped;

        // Lignes à afficher, ligne en cours et part chantée.
        let (texts, target, fill): (Vec<String>, f32, Option<f32>) = match self.synced_lyrics() {
            Some(Lyrics::Synced(lines)) => {
                let shifted = self.shifted_position(position);
                let current = solarsound::lyrics::line_at(lines, shifted).filter(|_| playing);
                (
                    lines.iter().map(|line| line.text.clone()).collect(),
                    current.map_or(-1.0, |i| i as f32),
                    current.map(|i| sung_part(lines, i, shifted)),
                )
            }
            Some(Lyrics::Plain(text)) => {
                let texts: Vec<String> = text.lines().map(str::to_owned).collect();
                let part = self
                    .duration
                    .map_or(0.0, |d| position.as_secs_f32() / d.as_secs_f32().max(1.0));
                let target = (part * texts.len() as f32)
                    .floor()
                    .min(texts.len().saturating_sub(1) as f32);
                (texts, target, None)
            }
            Some(Lyrics::Instrumental) => {
                (vec!["♪  Morceau instrumental  ♪".to_owned()], 0.0, None)
            }
            None => (vec![self.lyrics_status_text().to_owned()], 0.0, None),
        };
        self.karaoke.advance(dt, target, &self.visual_levels);

        let mut close = false;
        let mut clicked_line = None;
        let synced = matches!(self.synced_lyrics(), Some(Lyrics::Synced(_)));
        let mut config = self.karaoke.config;
        let mut show_settings = self.karaoke.show_settings;
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(bg()))
            .show(context, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter_at(rect);
                paint_scene(&painter, rect, &self.karaoke, &self.visual_levels);

                let (w, h) = (rect.width(), rect.height());
                let middle = pos2(rect.center().x, rect.top() + h * 0.45);
                // Voile derrière les paroles, à l'opposé de la couleur du texte.
                let dark_text = luminance(text_primary()) < 0.18;
                let veil = mix(
                    bg(),
                    if dark_text {
                        Color32::WHITE
                    } else {
                        Color32::BLACK
                    },
                    0.55,
                );
                veil_band(&painter, rect, veil, config.veil);
                let pending = readable(text_primary(), veil, 7.0);
                let mut sung = readable(accent(), veil, 4.5);
                // La partie chantée doit se distinguer du reste.
                if contrast(sung, pending) < 1.25 {
                    sung = readable(accent_dark(), veil, 3.0);
                }

                let base = (h / 1080.0).max(0.55) * TEXT_PIXELS / FONT_SIZE
                    * config.text_size.clamp(0.6, 1.8);
                let roll = self.karaoke.roll;
                let first = (roll.floor() - 3.0).max(0.0) as usize;
                let last = ((roll.ceil() + 4.0).max(0.0) as usize).min(texts.len());
                let shown = |index: usize| {
                    if texts[index].is_empty() {
                        "♪"
                    } else {
                        &texts[index]
                    }
                };
                let focus = |index: usize| (1.0 - (index as f32 - roll).abs()).clamp(0.0, 1.0);
                let other = config.other_size.clamp(0.3, 1.0);
                let scale_of = |index: usize| base * (other + (1.0 - other) * focus(index));
                let wrap = w * 0.9;
                // Les lignes sont empilées selon leur vraie hauteur : une phrase
                // sur deux rangées ne recouvre pas ses voisines.
                let gap = FONT_SIZE * base * 0.45;
                let mut centers = Vec::new();
                let mut heights: Vec<f32> = Vec::new();
                for index in first..last {
                    let scale = scale_of(index);
                    let height = layout(&painter, shown(index), wrap / scale).rect.height() * scale;
                    let center = match (centers.last(), heights.last()) {
                        (Some(&previous), Some(&above)) => previous + (above + height) / 2.0 + gap,
                        _ => 0.0,
                    };
                    centers.push(center);
                    heights.push(height);
                }
                let middle_flat =
                    flat_position(&centers, roll - first as f32, FONT_SIZE * base * 1.6);
                let radius = h * 0.38;
                for (index, center) in (first..last).zip(&centers) {
                    let angle = (center - middle_flat) / radius;
                    if angle.abs() > 1.4 {
                        continue;
                    }
                    // Projection sur un cylindre : écrasement vertical et
                    // estompage vers le haut et le bas.
                    let scale = scale_of(index);
                    let active = target >= 0.0 && index == target as usize;
                    let at = middle + vec2(0.0, angle.sin() * radius);
                    let mut hovered = false;
                    if synced {
                        let size = layout(&painter, shown(index), wrap / scale).rect.size() * scale;
                        let area = Rect::from_center_size(at, vec2(size.x, size.y * angle.cos()))
                            .expand2(vec2(18.0, 4.0));
                        let response = ui.interact(
                            area,
                            egui::Id::new(("karaoke-line", index)),
                            egui::Sense::click(),
                        );
                        hovered = response.hovered();
                        if hovered {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            painter.rect_filled(area, 12.0, alpha(accent(), 0.16));
                        }
                        if response.clicked() {
                            clicked_line = Some(index);
                        }
                    }
                    paint_line(
                        &painter,
                        shown(index),
                        at,
                        vec2(scale, scale * angle.cos()),
                        wrap,
                        if hovered {
                            1.0
                        } else {
                            angle.cos().powf(1.8) * (0.55 + 0.45 * focus(index))
                        },
                        fill.filter(|_| active),
                        (pending, sung, veil),
                    );
                }

                painter.text(
                    pos2(rect.left() + 28.0, rect.top() + 34.0),
                    egui::Align2::LEFT_CENTER,
                    &title,
                    super::style::light_font(20.0),
                    readable(text_primary(), bg(), 4.5),
                );

                let button = Rect::from_center_size(
                    pos2(rect.right() - 38.0, rect.top() + 36.0),
                    vec2(44.0, 44.0),
                );
                let response = ui
                    .interact(button, egui::Id::new("karaoke-close"), egui::Sense::click())
                    .on_hover_text("Quitter le plein écran  ( Échap )");
                let fill_color = if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    alpha(accent(), 0.9)
                } else {
                    alpha(veil, 0.6)
                };
                let cross = readable(
                    text_primary(),
                    if response.hovered() { accent() } else { veil },
                    4.5,
                );
                painter.circle(
                    button.center(),
                    22.0,
                    fill_color,
                    Stroke::new(1.2_f32, alpha(cross, 0.5)),
                );
                for side in [-1.0, 1.0] {
                    painter.line_segment(
                        [
                            button.center() + vec2(-7.0, -7.0 * side),
                            button.center() + vec2(7.0, 7.0 * side),
                        ],
                        Stroke::new(2.2_f32, cross),
                    );
                }
                close = response.clicked();

                let gear = button.translate(vec2(-56.0, 0.0));
                let response = ui
                    .interact(gear, egui::Id::new("karaoke-gear"), egui::Sense::click())
                    .on_hover_text("Réglages de l'animation");
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let ink = readable(text_primary(), veil, 4.5);
                painter.circle(
                    gear.center(),
                    22.0,
                    alpha(veil, 0.6),
                    Stroke::new(1.2_f32, alpha(ink, 0.5)),
                );
                // Trois curseurs.
                for (row, knob) in [(-7.0, 4.0), (0.0, -5.0), (7.0, 1.0)] {
                    let center = gear.center() + vec2(0.0, row);
                    painter.line_segment(
                        [center - vec2(9.0, 0.0), center + vec2(9.0, 0.0)],
                        Stroke::new(1.8_f32, ink),
                    );
                    painter.circle_filled(center + vec2(knob, 0.0), 3.0, ink);
                }
                if response.clicked() {
                    show_settings = !show_settings;
                }
            });
        if show_settings {
            let mut changed = false;
            egui::Window::new("Réglages du karaoké")
                .anchor(egui::Align2::RIGHT_TOP, vec2(-16.0, 72.0))
                .collapsible(false)
                .resizable(false)
                .show(context, |ui| {
                    changed = settings_controls(ui, &mut config);
                });
            if changed {
                self.set_karaoke_config(config);
            }
        }
        self.karaoke.show_settings = show_settings;
        if close {
            self.karaoke.set_open(context, false);
        }
        let start = match (clicked_line, self.synced_lyrics()) {
            (Some(index), Some(Lyrics::Synced(lines))) => lines.get(index).map(|line| line.start),
            _ => None,
        };
        if let Some(start) = start {
            self.play_from_lyric(start);
        }
        context.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roll_overshoots_a_little_then_settles() {
        let mut karaoke = Karaoke::default();
        let mut highest = 0.0_f32;
        for _ in 0..120 {
            karaoke.advance(1.0 / 60.0, 1.0, &[]);
            highest = highest.max(karaoke.roll);
        }
        assert!(highest > 1.02 && highest < 1.2, "{highest}");
        assert!((karaoke.roll - 1.0).abs() < 0.01);
    }

    #[test]
    fn saved_settings_are_restored_and_missing_ones_get_defaults() {
        let saved = serde_json::json!({ "flash": 0.0 });
        let config = Config::from_session(&saved);
        assert_eq!(config.flash, 0.0);
        assert_eq!(config.text_size, Config::default().text_size);
    }

    #[test]
    fn text_stays_readable_on_light_and_dark_themes() {
        for back in [
            Color32::from_rgb(15, 13, 10),
            Color32::from_rgb(255, 190, 53),
        ] {
            let text = readable(Color32::from_rgb(255, 255, 80), back, 4.5);
            assert!(contrast(text, back) >= 4.5);
        }
    }

    #[test]
    fn a_line_fills_before_the_next_one() {
        let line = |seconds, text: &str| LyricLine {
            start: Duration::from_secs(seconds),
            text: text.to_owned(),
        };
        let lines = [line(10, "bonjour le soleil"), line(12, "suite")];
        assert_eq!(sung_part(&lines, 0, Duration::from_secs(10)), 0.0);
        assert_eq!(sung_part(&lines, 0, Duration::from_secs(12)), 1.0);
    }
}

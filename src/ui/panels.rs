//! Onglets Vidéo, 5.1, Égaliseur, Rotation et Vinyle, calqués sur les
//! panneaux PyQt6 d'origine.
//!
//! NB : l'état de ces panneaux (`PanelState`) vit uniquement dans l'interface
//! pour l'instant ; il n'est pas encore relié au moteur audio ni sauvegardé
//! dans la session.

use eframe::egui::{self, pos2, vec2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui};

use solarsound::audio::SpatialConfig;

use super::style;
use super::{
    accent, accent_dark, bg, bg_list, bg_secondary, border, border_bright, text_muted,
    text_primary, text_secondary, SolarSoundApp,
};

const CH_CENTER: Color32 = Color32::from_rgb(0xe8, 0xd5, 0xa0);
const CH_SURROUND: Color32 = Color32::from_rgb(0x7e, 0xcf, 0xcf);
const CH_LFE: Color32 = Color32::from_rgb(0xff, 0x6b, 0x35);

pub(super) struct SpatialUi {
    gains: [f32; 6],
    double_front: bool,
    blend: f32,
    phase: bool,
    phase_blend: f32,
    lfe: bool,
    lfe_cutoff: f32,
    lfe_gain: f32,
    separation: f32,
    mono: bool,
    invert: bool,
    /// Non affiché dans cet onglet, mais conservé pour la sauvegarde.
    master_volume: f32,
}

impl SpatialUi {
    fn from_config(config: &SpatialConfig) -> Self {
        Self {
            // Ordre des curseurs : FL, C, FR, SL, SR, LFE.
            gains: [
                config.gain_fl,
                config.gain_c,
                config.gain_fr,
                config.gain_sl,
                config.gain_sr,
                config.gain_lfe,
            ],
            double_front: config.double_front_to_surround,
            blend: config.surround_blend,
            phase: config.phase_to_surround,
            phase_blend: config.phase_rear_blend,
            lfe: config.mix_to_lfe,
            lfe_cutoff: config.lfe_low_pass_hz,
            lfe_gain: config.lfe_gain,
            separation: config.stereo_separation,
            mono: config.mix_mono,
            invert: config.invert_stereo,
            master_volume: config.master_volume,
        }
    }
}

pub(super) struct EqUi {
    enabled: bool,
    preset: String,
    free_mode: bool,
    gains: [f32; 8],
    free_points: Vec<(f32, f32)>,
    drag_point: Option<usize>,
    custom_presets: Vec<(String, [f32; 8])>,
    save_dialog: Option<String>,
}

pub(super) struct RotationUi {
    enabled: bool,
    speed: f32,
    spread: f32,
    angle: f32,
    orbit: f32,
}

pub(super) struct VinylUi {
    enabled: bool,
    speed: f32,
    random: f32,
    wow_amount: f32,
    wow_rate: f32,
    flutter_amount: f32,
    flutter_rate: f32,
    crackle_density: f32,
    crackle_amplitude: f32,
    crackle_ms: f32,
    hiss: f32,
    phase: f32,
    history: Vec<f32>,
}

pub(super) struct PanelState {
    spatial: SpatialUi,
    eq: EqUi,
    rotation: RotationUi,
    vinyl: VinylUi,
}

const EQ_FREQUENCIES: [f32; 8] = [20.0, 80.0, 200.0, 500.0, 1250.0, 3000.0, 7500.0, 16000.0];
const EQ_PRESETS: [(&str, [f32; 8]); 4] = [
    ("Plat", [0.0; 8]),
    ("Bass boost", [5.0, 6.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0]),
    ("Vocal", [-2.0, -1.0, 0.0, 2.0, 3.0, 2.0, 1.0, 0.0]),
    ("Rock", [4.0, 3.0, 1.0, -1.0, -2.0, 1.0, 3.0, 4.0]),
];

impl PanelState {
    /// État des panneaux d'après la configuration enregistrée dans la session.
    pub(super) fn with_spatial(config: &SpatialConfig) -> Self {
        let defaults = Self::default();
        Self {
            spatial: SpatialUi::from_config(config),
            rotation: RotationUi {
                enabled: config.rotation_enabled,
                speed: config.rotation_speed,
                spread: config.rotation_spread,
                ..defaults.rotation
            },
            ..defaults
        }
    }

    /// Configuration moteur correspondant aux onglets 5.1 et Rotation.
    pub(super) fn spatial_config(&self) -> SpatialConfig {
        let spatial = &self.spatial;
        SpatialConfig {
            gain_fl: spatial.gains[0],
            gain_c: spatial.gains[1],
            gain_fr: spatial.gains[2],
            gain_sl: spatial.gains[3],
            gain_sr: spatial.gains[4],
            gain_lfe: spatial.gains[5],
            double_front_to_surround: spatial.double_front,
            surround_blend: spatial.blend,
            phase_to_surround: spatial.phase,
            phase_rear_blend: spatial.phase_blend,
            mix_to_lfe: spatial.lfe,
            lfe_low_pass_hz: spatial.lfe_cutoff,
            lfe_gain: spatial.lfe_gain,
            master_volume: spatial.master_volume,
            stereo_separation: spatial.separation,
            mix_mono: spatial.mono,
            invert_stereo: spatial.invert,
            rotation_enabled: self.rotation.enabled,
            rotation_speed: self.rotation.speed,
            rotation_spread: self.rotation.spread,
        }
    }
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            spatial: SpatialUi::from_config(&SpatialConfig::default()),
            eq: EqUi {
                enabled: true,
                preset: "Plat".to_owned(),
                free_mode: false,
                gains: [0.0; 8],
                free_points: EQ_FREQUENCIES.iter().map(|&f| (f, 0.0)).collect(),
                drag_point: None,
                custom_presets: Vec::new(),
                save_dialog: None,
            },
            rotation: RotationUi {
                enabled: false,
                speed: 0.10,
                spread: 0.5,
                angle: 1.0,
                orbit: 0.0,
            },
            vinyl: VinylUi {
                enabled: false,
                speed: 1.0,
                random: 0.002,
                wow_amount: 0.004,
                wow_rate: 0.8,
                flutter_amount: 0.001,
                flutter_rate: 8.0,
                crackle_density: 40.0,
                crackle_amplitude: 0.08,
                crackle_ms: 3.5,
                hiss: 0.004,
                phase: 0.0,
                history: vec![1.0; 200],
            },
        }
    }
}

// ───────────────────────── Aides de mise en page ─────────────────────────

fn page<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::none()
        .inner_margin(egui::Margin::same(8.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            add_contents(ui)
        })
        .inner
}

fn caption(ui: &mut Ui, text: &str, extra_top: f32) {
    ui.add_space(extra_top);
    ui.vertical_centered(|ui| {
        style::spaced_label(ui, text, FontId::proportional(10.0), text_muted(), 3.0);
    });
}

fn value_text(ui: &mut Ui, width: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::monospace(12.0),
        accent(),
    );
}

/// Ligne « nom — curseur — valeur » (ChannelSlider Python).
fn channel_slider(ui: &mut Ui, name: &str, color: Color32, value: &mut f32) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (label, _) = ui.allocate_exact_size(vec2(30.0, 20.0), Sense::hover());
        ui.painter().text(
            label.right_center(),
            egui::Align2::RIGHT_CENTER,
            name,
            style::bold_font(11.0),
            color,
        );
        let width = (ui.available_width() - 30.0 - 8.0).max(40.0);
        let mut v = *value;
        if style::slider_h(ui, &mut v, 0.0..=2.0, width, color, 5.0).changed() {
            *value = (v * 100.0).round() / 100.0;
            changed = true;
        }
        let (rect, _) = ui.allocate_exact_size(vec2(30.0, 20.0), Sense::hover());
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            format!("{:.1}", *value),
            FontId::monospace(11.0),
            text_secondary(),
        );
    });
    changed
}

/// Ligne « libellé : curseur valeur ».
fn slider_row(
    ui: &mut Ui,
    label: &str,
    label_width: Option<f32>,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    enabled: bool,
    text: &str,
    value_width: f32,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        match label_width {
            Some(width) => {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
                ui.painter().text(
                    rect.left_center(),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(11.0),
                    text_primary(),
                );
            }
            None => {
                ui.label(label);
            }
        }
        let width = (ui.available_width() - value_width - 8.0).max(40.0);
        ui.add_enabled_ui(enabled, |ui| {
            if style::slider_h(ui, value, range, width, accent(), 4.0).changed() {
                changed = true;
            }
        });
        value_text(ui, value_width, text);
    });
    changed
}

fn push_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(egui::Button::new(label))
}

// ───────────────────────── Implémentation des onglets ─────────────────────────

impl SolarSoundApp {
    fn refresh_spatial_indicator(&mut self) {
        let spatial = &self.panels.spatial;
        let mut active = Vec::new();
        if spatial.double_front {
            active.push("SURROUND");
        }
        if spatial.lfe {
            active.push("LFE");
        }
        self.mode_indicator_override = Some(if active.is_empty() {
            "STÉRÉO".to_owned()
        } else {
            active.join(" + ")
        });
    }

    pub(super) fn draw_spatial_tab(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let s = &mut self.panels.spatial;
        page(ui, |ui| {
            style::group_box(ui, "MIXAGE DES CANAUX 5.1", |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                caption(ui, "— AVANT —", 0.0);
                changed |= channel_slider(ui, "FL", accent(), &mut s.gains[0]);
                changed |= channel_slider(ui, "C", CH_CENTER, &mut s.gains[1]);
                changed |= channel_slider(ui, "FR", accent(), &mut s.gains[2]);
                caption(ui, "— SURROUND + LFE —", 4.0);
                changed |= channel_slider(ui, "SL", CH_SURROUND, &mut s.gains[3]);
                changed |= channel_slider(ui, "SR", CH_SURROUND, &mut s.gains[4]);
                changed |= channel_slider(ui, "LFE", CH_LFE, &mut s.gains[5]);
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new("0.0 = muet  ·  1.0 = normal  ·  2.0 = amplifié")
                            .size(10.0)
                            .color(border_bright()),
                    );
                });
            });
            style::group_box(ui, "DOUBLEMENT FAÇADE → SURROUND", |ui| {
                changed |= style::checkbox(
                    ui,
                    &mut s.double_front,
                    "Copier le stéréo avant vers les enceintes surround",
                )
                .changed();
                let text = format!("{:.0}%", s.blend * 100.0);
                changed |= slider_row(
                    ui,
                    "Ratio de mélange :",
                    None,
                    &mut s.blend,
                    0.0..=1.0,
                    s.double_front,
                    &text,
                    40.0,
                );
            });
            style::group_box(ui, "EFFET PHASE : AVANT / ARRIÈRE", |ui| {
                changed |= style::checkbox(
                    ui,
                    &mut s.phase,
                    "Envoyer le signal hors phase vers les surrounds",
                )
                .changed();
                let text = format!("{:.0}%", s.phase_blend * 100.0);
                changed |= slider_row(
                    ui,
                    "Intensité arrière :",
                    None,
                    &mut s.phase_blend,
                    0.0..=1.0,
                    s.phase,
                    &text,
                    40.0,
                );
            });
            style::group_box(ui, "MIXAGE MONO → CAISSON DE BASSE (LFE)", |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                changed |=
                    style::checkbox(ui, &mut s.lfe, "Activer le mixage mono vers le caisson")
                        .changed();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(150.0, 28.0), Sense::hover());
                    ui.painter().text(
                        rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        "Fréquence de coupure :",
                        FontId::proportional(13.0),
                        text_primary(),
                    );
                    ui.add_enabled_ui(s.lfe, |ui| {
                        let width = (ui.available_width() - 43.0).max(80.0);
                        changed |= ui
                            .add_sized(
                                [width, 28.0],
                                egui::DragValue::new(&mut s.lfe_cutoff)
                                    .range(40.0..=300.0)
                                    .speed(1.0)
                                    .fixed_decimals(2)
                                    .suffix(" Hz"),
                            )
                            .changed();
                    });
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(150.0, 20.0), Sense::hover());
                    ui.painter().text(
                        rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        "Gain LFE :",
                        FontId::proportional(13.0),
                        text_primary(),
                    );
                    let width = (ui.available_width() - 35.0 - 8.0).max(40.0);
                    ui.add_enabled_ui(s.lfe, |ui| {
                        let mut v = s.lfe_gain;
                        if style::slider_h(ui, &mut v, 0.0..=2.0, width, accent(), 4.0).changed() {
                            s.lfe_gain = (v * 100.0).round() / 100.0;
                            changed = true;
                        }
                    });
                    value_text(ui, 35.0, &format!("{:.1}", s.lfe_gain));
                });
            });
            style::group_box(ui, "OPTIONS STÉRÉO", |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let text = format!("{}°", (s.separation * 180.0) as i32);
                changed |= slider_row(
                    ui,
                    "Séparation stéréo :",
                    None,
                    &mut s.separation,
                    0.0..=1.0,
                    !s.mono,
                    &text,
                    36.0,
                );
                ui.label(
                    egui::RichText::new("0° = mono   ·   180° = stéréo complet")
                        .size(10.0)
                        .color(text_muted()),
                );
                changed |= style::checkbox(ui, &mut s.mono, "Mixer en mono  (L+R)/2").changed();
                changed |= style::checkbox(ui, &mut s.invert, "Inverser stéréo  (L ↔ R)").changed();
            });
        });
        if changed {
            self.refresh_spatial_indicator();
        }
    }

    pub(super) fn draw_equalizer_tab(&mut self, ui: &mut Ui) {
        let eq = &mut self.panels.eq;
        page(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let label = "EQ actif";
                let (fill, stroke, text_color) = if eq.enabled {
                    (accent_dark(), accent(), Color32::from_rgb(0xf5, 0xe6, 0xc0))
                } else {
                    (bg_secondary(), border_bright(), text_secondary())
                };
                let button = egui::Button::new(
                    egui::RichText::new(label)
                        .color(text_color)
                        .font(style::bold_font(12.0)),
                )
                .fill(fill)
                .stroke(Stroke::new(1.0, stroke));
                if ui.add(button).clicked() {
                    eq.enabled = !eq.enabled;
                }
                ui.label("Preset");
                let button_width = 100.0 + 80.0 + 16.0 + 16.0;
                let combo_width = (ui.available_width() - button_width - 20.0).max(120.0);
                let mut selected = None;
                egui::ComboBox::from_id_salt("eq-preset")
                    .width(combo_width)
                    .selected_text(eq.preset.clone())
                    .show_ui(ui, |ui| {
                        for (name, gains) in EQ_PRESETS {
                            if ui.selectable_label(eq.preset == name, name).clicked() {
                                selected = Some((name.to_owned(), gains));
                            }
                        }
                        for (name, gains) in &eq.custom_presets {
                            if ui.selectable_label(&eq.preset == name, name).clicked() {
                                selected = Some((name.clone(), *gains));
                            }
                        }
                    });
                if let Some((name, gains)) = selected {
                    eq.preset = name;
                    eq.gains = gains;
                    eq.free_points = EQ_FREQUENCIES.iter().copied().zip(gains).collect();
                }
                if push_button(ui, "Enregistrer").clicked() {
                    eq.save_dialog = Some(eq.preset.clone());
                }
                let deletable = eq.custom_presets.iter().any(|(name, _)| name == &eq.preset);
                if ui
                    .add_enabled(deletable, egui::Button::new("Supprimer"))
                    .clicked()
                {
                    let current = eq.preset.clone();
                    eq.custom_presets.retain(|(name, _)| name != &current);
                    eq.preset = "Plat".to_owned();
                }
            });
            let mut free = eq.free_mode;
            egui::ComboBox::from_id_salt("eq-mode")
                .width(ui.available_width() - 8.0)
                .selected_text(if free {
                    "Courbe libre"
                } else {
                    "Curseurs par bandes"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut free, false, "Curseurs par bandes");
                    ui.selectable_value(&mut free, true, "Courbe libre");
                });
            eq.free_mode = free;
            if eq.free_mode {
                draw_eq_curve(ui, eq);
            } else {
                draw_eq_bands(ui, eq);
            }
        });
        if let Some(name) = self.panels.eq.save_dialog.clone() {
            let mut name = name;
            let mut close = false;
            let mut confirm = false;
            egui::Window::new("Enregistrer le preset")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    ui.label("Nom du preset :");
                    ui.text_edit_singleline(&mut name);
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            confirm = true;
                        }
                        if ui.button("Annuler").clicked() {
                            close = true;
                        }
                    });
                });
            let eq = &mut self.panels.eq;
            if confirm && !name.trim().is_empty() {
                let name = name.trim().to_owned();
                let gains = eq.gains;
                eq.custom_presets.retain(|(existing, _)| existing != &name);
                eq.custom_presets.push((name.clone(), gains));
                eq.preset = name;
                eq.save_dialog = None;
            } else if close {
                eq.save_dialog = None;
            } else {
                eq.save_dialog = Some(name);
            }
        }
    }

    pub(super) fn draw_rotation_tab(&mut self, ui: &mut Ui) {
        let time = ui.input(|input| input.stable_dt).min(0.1);
        let r = &mut self.panels.rotation;
        if r.enabled {
            r.orbit = (r.orbit + r.speed * std::f32::consts::TAU * time) % std::f32::consts::TAU;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        page(ui, |ui| {
            style::checkbox_with_font(
                ui,
                &mut r.enabled,
                "Activer la rotation orbitale",
                style::bold_font(13.0),
            );
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                let (rect, _) = ui.allocate_exact_size(vec2(180.0, 180.0), Sense::hover());
                paint_rotation_view(ui, rect, r);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    let enabled = r.enabled;
                    ui.add_enabled_ui(enabled, |ui| {
                        style::group_box(ui, "VITESSE DE ROTATION", |ui| {
                            let text = format!("{:.2} tr/s", r.speed);
                            let mut value = r.speed;
                            slider_row(ui, "", None, &mut value, 0.01..=2.0, true, &text, 70.0);
                            r.speed = (value * 100.0).round() / 100.0;
                            ui.columns(3, |columns| {
                                for (column, (label, speed)) in columns.iter_mut().zip([
                                    ("Lent", 0.05),
                                    ("Moyen", 0.20),
                                    ("Rapide", 0.80),
                                ]) {
                                    if column
                                        .add_sized(
                                            [column.available_width(), 28.0],
                                            egui::Button::new(label),
                                        )
                                        .clicked()
                                    {
                                        r.speed = speed;
                                    }
                                }
                            });
                        });
                        style::group_box(ui, "ÉTALEMENT ANGULAIRE", |ui| {
                            let text = format!("{:.0} %", r.spread * 100.0);
                            slider_row(ui, "", None, &mut r.spread, 0.0..=1.0, true, &text, 50.0);
                            ui.label(
                                egui::RichText::new("0 % = 1 enceinte   /   100 % = 3 enceintes")
                                    .size(10.0)
                                    .color(text_muted()),
                            );
                        });
                        style::group_box(ui, "ANGLE ENTRE L ET R", |ui| {
                            let text = format!("{:.0}°", r.angle * 180.0);
                            slider_row(ui, "", None, &mut r.angle, 0.0..=1.0, true, &text, 50.0);
                            ui.label(
                                egui::RichText::new("0° = mono   /   180° = opposé (défaut)")
                                    .size(10.0)
                                    .color(text_muted()),
                            );
                        });
                    });
                });
            });
            ui.add_space(8.0);
            for (color, text) in [
                (
                    Color32::from_rgb(0xff, 0x6b, 0x35),
                    "La source gauche (orange) tourne en continu autour des 4 enceintes.",
                ),
                (
                    Color32::from_rgb(0x3a, 0x86, 0xd4),
                    "La source droite (bleu) reste à l'opposé exact.",
                ),
            ] {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(
                        Rect::from_center_size(dot.center(), vec2(8.0, 8.0)),
                        2.0,
                        color,
                    );
                    ui.label(egui::RichText::new(text).size(11.0).color(text_secondary()));
                });
            }
        });
    }

    pub(super) fn draw_vinyl_tab(&mut self, ui: &mut Ui) {
        let dt = ui.input(|input| input.stable_dt).min(0.1);
        let v = &mut self.panels.vinyl;
        v.phase += dt;
        let wow = v.wow_amount * (std::f32::consts::TAU * v.wow_rate * v.phase).sin();
        let flutter = v.flutter_amount * (std::f32::consts::TAU * v.flutter_rate * v.phase).sin();
        v.history.push((v.speed + wow + flutter).max(0.1));
        if v.history.len() > 200 {
            v.history.remove(0);
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(40));
        page(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                style::checkbox_with_font(
                    ui,
                    &mut v.enabled,
                    "Activer l'effet vinyle",
                    style::bold_font(13.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (label, preset) in [
                        (
                            "Très usé",
                            [
                                0.98, 0.008, 0.012, 1.2, 0.004, 10.0, 150.0, 0.18, 6.0, 0.010,
                            ],
                        ),
                        (
                            "Usé",
                            [1.0, 0.002, 0.004, 0.8, 0.001, 8.0, 40.0, 0.08, 3.5, 0.004],
                        ),
                        (
                            "Neuf",
                            [1.0, 0.0005, 0.001, 0.6, 0.0003, 6.0, 5.0, 0.04, 2.0, 0.001],
                        ),
                    ] {
                        if ui
                            .add_sized(
                                [ui.spacing().interact_size.x, 26.0],
                                egui::Button::new(label),
                            )
                            .clicked()
                        {
                            v.speed = preset[0];
                            v.random = preset[1];
                            v.wow_amount = preset[2];
                            v.wow_rate = preset[3];
                            v.flutter_amount = preset[4];
                            v.flutter_rate = preset[5];
                            v.crackle_density = preset[6];
                            v.crackle_amplitude = preset[7];
                            v.crackle_ms = preset[8];
                            v.hiss = preset[9];
                        }
                    }
                });
            });
            paint_wow_flutter(ui, v);
            let enabled = v.enabled;
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let total = ui.available_width() - 10.0;
                    let left_width = (total * 0.28).clamp(300.0, 360.0);
                    let right_width = total - left_width;
                    let origin = ui.cursor().min;
                    ui.allocate_new_ui(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_min_size(origin, vec2(left_width, 2000.0)))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            style::group_box(ui, "MOTEUR", |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                let mut speed = v.speed * 100.0;
                                let text = format!("{:.2}x", v.speed);
                                if slider_row(
                                    ui,
                                    "Vitesse :",
                                    None,
                                    &mut speed,
                                    1.0..=200.0,
                                    true,
                                    &text,
                                    44.0,
                                ) {
                                    v.speed = (speed.round()) / 100.0;
                                }
                                let mut random = v.random * 5000.0;
                                let text = format!("{:.1}%", random / 50.0);
                                if slider_row(
                                    ui,
                                    "Aléatoire :",
                                    None,
                                    &mut random,
                                    0.0..=100.0,
                                    true,
                                    &text,
                                    44.0,
                                ) {
                                    v.random = random.round() / 5000.0;
                                }
                            });
                        },
                    );
                    let origin = ui.cursor().min;
                    ui.allocate_new_ui(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_min_size(origin, vec2(right_width, 2000.0)))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            style::group_box(ui, "WOW & FLUTTER", |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                let mut value = v.wow_amount * 5000.0;
                                let text = format!("{:.1}%", value / 50.0);
                                if slider_row(
                                    ui,
                                    "Wow (amplitude) :",
                                    Some(150.0),
                                    &mut value,
                                    0.0..=100.0,
                                    true,
                                    &text,
                                    60.0,
                                ) {
                                    v.wow_amount = value.round() / 5000.0;
                                }
                                let mut value = v.wow_rate * 100.0;
                                let text = format!("{:.2} Hz", value / 100.0);
                                if slider_row(
                                    ui,
                                    "Wow (fréquence) :",
                                    Some(150.0),
                                    &mut value,
                                    5.0..=300.0,
                                    true,
                                    &text,
                                    60.0,
                                ) {
                                    v.wow_rate = value.round() / 100.0;
                                }
                                let mut value = v.flutter_amount * 10000.0;
                                let text = format!("{:.2}%", value / 100.0);
                                if slider_row(
                                    ui,
                                    "Flutter (amplitude) :",
                                    Some(150.0),
                                    &mut value,
                                    0.0..=100.0,
                                    true,
                                    &text,
                                    60.0,
                                ) {
                                    v.flutter_amount = value.round() / 10000.0;
                                }
                                let mut value = v.flutter_rate * 100.0;
                                let text = format!("{:.1} Hz", value / 100.0);
                                if slider_row(
                                    ui,
                                    "Flutter (fréquence) :",
                                    Some(150.0),
                                    &mut value,
                                    100.0..=2000.0,
                                    true,
                                    &text,
                                    60.0,
                                ) {
                                    v.flutter_rate = value.round() / 100.0;
                                }
                            });
                        },
                    );
                });
                style::group_box(ui, "CRÉPITEMENTS & BRUIT DE FOND", |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let half = (ui.available_width() * 0.55).min(640.0);
                    ui.allocate_ui(vec2(half, 0.0), |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let mut value = v.crackle_density;
                        let text = format!("{}", value as i32);
                        if slider_row(
                            ui,
                            "Densité (clics/s) :",
                            Some(120.0),
                            &mut value,
                            0.0..=300.0,
                            true,
                            &text,
                            60.0,
                        ) {
                            v.crackle_density = value.round();
                        }
                        let mut value = v.crackle_amplitude * 100.0;
                        let text = format!("{}%", value as i32);
                        if slider_row(
                            ui,
                            "Amplitude :",
                            Some(120.0),
                            &mut value,
                            0.0..=100.0,
                            true,
                            &text,
                            60.0,
                        ) {
                            v.crackle_amplitude = value.round() / 100.0;
                        }
                        let mut value = v.crackle_ms * 2.0;
                        let text = format!("{:.1} ms", value / 2.0);
                        if slider_row(
                            ui,
                            "Durée clic (ms) :",
                            Some(120.0),
                            &mut value,
                            1.0..=50.0,
                            true,
                            &text,
                            60.0,
                        ) {
                            v.crackle_ms = value.round() / 2.0;
                        }
                        let mut value = v.hiss * 5000.0;
                        let text = format!("{:.1}%", value / 50.0);
                        if slider_row(
                            ui,
                            "Bruit de fond (hiss) :",
                            Some(120.0),
                            &mut value,
                            0.0..=100.0,
                            true,
                            &text,
                            60.0,
                        ) {
                            v.hiss = value.round() / 5000.0;
                        }
                    });
                });
            });
        });
    }
}

// ───────────────────────── Dessins spécifiques ─────────────────────────

fn eq_x(plot: Rect, frequency: f32) -> f32 {
    let span = (20000.0_f32).log10() - (20.0_f32).log10();
    plot.left() + ((frequency.max(20.0).log10() - (20.0_f32).log10()) / span) * plot.width()
}

fn eq_y(plot: Rect, gain: f32) -> f32 {
    plot.center().y - gain / 12.0 * plot.height() * 0.5
}

fn draw_eq_curve(ui: &mut Ui, eq: &mut EqUi) {
    let height = (ui.available_height() - 40.0).clamp(220.0, 420.0);
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width() - 8.0, height),
        Sense::click_and_drag(),
    );
    let plot = Rect::from_min_max(
        pos2(rect.left() + 46.0, rect.top() + 14.0),
        pos2(rect.right() - 14.0, rect.bottom() - 26.0),
    );
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 6.0, bg_list());
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, border()));
    for gain in [-12.0_f32, -6.0, 0.0, 6.0, 12.0] {
        let y = eq_y(plot, gain);
        painter.hline(plot.x_range(), y, Stroke::new(1.0, border()));
        painter.text(
            pos2(rect.left() + 10.0, y),
            egui::Align2::LEFT_CENTER,
            format!("{}{}", if gain >= 0.0 { "+" } else { "" }, gain as i32),
            FontId::proportional(10.0),
            text_muted(),
        );
    }
    for frequency in EQ_FREQUENCIES {
        let x = eq_x(plot, frequency);
        painter.vline(x, plot.y_range(), Stroke::new(1.0, border()));
        painter.text(
            pos2(x, plot.bottom() + 14.0),
            egui::Align2::CENTER_CENTER,
            format!("{}", frequency as i32),
            FontId::proportional(10.0),
            text_muted(),
        );
    }
    let to_screen = |(frequency, gain): (f32, f32)| pos2(eq_x(plot, frequency), eq_y(plot, gain));
    let from_screen = |position: Pos2| -> (f32, f32) {
        let span = (20000.0_f32).log10() - (20.0_f32).log10();
        let t = ((position.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        let frequency = 10.0_f32.powf((20.0_f32).log10() + t * span);
        let gain =
            ((plot.center().y - position.y) / (plot.height() * 0.5) * 12.0).clamp(-12.0, 12.0);
        (frequency.clamp(20.0, 20000.0), (gain * 2.0).round() / 2.0)
    };

    if let Some(pointer) = response.interact_pointer_pos() {
        if response.drag_started() {
            eq.drag_point = eq
                .free_points
                .iter()
                .position(|&point| to_screen(point).distance(pointer) < 12.0);
        }
        if let Some(index) = eq.drag_point {
            if response.dragged() {
                eq.free_points[index] = from_screen(pointer);
                eq.free_points
                    .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                eq.drag_point = eq
                    .free_points
                    .iter()
                    .position(|&point| to_screen(point).distance(pointer) < 40.0);
            }
        }
        if response.clicked_by(egui::PointerButton::Primary)
            && !eq
                .free_points
                .iter()
                .any(|&point| to_screen(point).distance(pointer) < 12.0)
            && plot.contains(pointer)
        {
            eq.free_points.push(from_screen(pointer));
            eq.free_points
                .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        }
        if response.secondary_clicked() && eq.free_points.len() > 2 {
            if let Some(index) = eq
                .free_points
                .iter()
                .position(|&point| to_screen(point).distance(pointer) < 12.0)
            {
                eq.free_points.remove(index);
            }
        }
    }
    if response.drag_stopped() {
        eq.drag_point = None;
    }

    // Courbe lissée (Catmull-Rom) à travers les points.
    let points: Vec<Pos2> = eq
        .free_points
        .iter()
        .map(|&point| to_screen(point))
        .collect();
    let mut curve = Vec::new();
    if points.len() >= 2 {
        for index in 0..points.len() - 1 {
            let p0 = points[index.saturating_sub(1)];
            let p1 = points[index];
            let p2 = points[index + 1];
            let p3 = points[(index + 2).min(points.len() - 1)];
            for step in 0..24 {
                let t = step as f32 / 24.0;
                let (t2, t3) = (t * t, t * t * t);
                let x = 0.5
                    * ((2.0 * p1.x)
                        + (-p0.x + p2.x) * t
                        + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
                        + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
                let y = 0.5
                    * ((2.0 * p1.y)
                        + (-p0.y + p2.y) * t
                        + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
                        + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
                curve.push(pos2(x, y.clamp(plot.top(), plot.bottom())));
            }
        }
        curve.push(points[points.len() - 1]);
    }
    if eq.enabled {
        painter.add(egui::Shape::line(curve, Stroke::new(2.0, accent())));
    } else {
        painter.add(egui::Shape::line(curve, Stroke::new(2.0, border_bright())));
    }
    for point in &points {
        painter.circle_filled(
            *point,
            5.0,
            if eq.enabled {
                accent()
            } else {
                border_bright()
            },
        );
    }
    ui.label(
        egui::RichText::new(
            "Gain en dB · clic dans le graphe pour ajouter un point · clic droit sur un point pour le supprimer",
        )
        .size(10.0)
        .color(text_secondary()),
    );
}

fn draw_eq_bands(ui: &mut Ui, eq: &mut EqUi) {
    egui::Frame::none()
        .fill(bg_list())
        .stroke(Stroke::new(1.0, border()))
        .rounding(6.0)
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let column = ui.available_width() / 8.0;
                for (index, frequency) in EQ_FREQUENCIES.iter().enumerate() {
                    ui.allocate_ui_with_layout(
                        vec2(column, 220.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            let mut gain = eq.gains[index];
                            let response =
                                style::slider_v(ui, &mut gain, -12.0..=12.0, 180.0, accent());
                            if response.changed() {
                                eq.gains[index] = (gain * 2.0).round() / 2.0;
                            }
                            if response.double_clicked() {
                                eq.gains[index] = 0.0;
                            }
                            response.on_hover_text(format!("{:+.1} dB", eq.gains[index]));
                            let label = if *frequency >= 1000.0 {
                                format!("{}k", frequency / 1000.0)
                            } else {
                                format!("{}", *frequency as i32)
                            };
                            ui.label(egui::RichText::new(label).size(10.0).color(text_muted()));
                        },
                    );
                }
            });
        });
    ui.label(
        egui::RichText::new("Gain en dB · double-clic sur un curseur pour le remettre à 0")
            .size(10.0)
            .color(text_secondary()),
    );
}

fn paint_rotation_view(ui: &Ui, rect: Rect, rotation: &RotationUi) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, bg());
    if !rotation.enabled {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "ROTATION\nDÉSACTIVÉE",
            FontId::proportional(13.0),
            border_bright(),
        );
        return;
    }
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5 - 20.0;
    painter.circle_filled(center, radius, Color32::from_rgb(0x1a, 0x15, 0x08));
    painter.circle_stroke(center, radius, Stroke::new(1.0, border()));
    painter.add(egui::Shape::dashed_line(
        &[
            pos2(center.x - radius, center.y),
            pos2(center.x + radius, center.y),
        ],
        Stroke::new(1.0, border()),
        4.0,
        3.0,
    ));
    painter.add(egui::Shape::dashed_line(
        &[
            pos2(center.x, center.y - radius),
            pos2(center.x, center.y + radius),
        ],
        Stroke::new(1.0, border()),
        4.0,
        3.0,
    ));
    let halo = |angle: f32, color: Color32| {
        let position = pos2(
            center.x + radius * 0.72 * angle.cos(),
            center.y - radius * 0.72 * angle.sin(),
        );
        let halo_radius = radius * (0.2 + rotation.spread * 0.45);
        for layer in (1..=12).rev() {
            let t = layer as f32 / 12.0;
            painter.circle_filled(
                position,
                halo_radius * t,
                style::rgba(color.r(), color.g(), color.b(), (180.0 / 12.0 * 1.2) as u8),
            );
        }
        painter.circle_filled(position, 5.0, color);
    };
    let angle_left = -rotation.orbit;
    halo(angle_left, accent());
    halo(
        angle_left + std::f32::consts::PI * rotation.angle,
        CH_SURROUND,
    );
    for (label, degrees) in [
        ("FL", 135.0_f32),
        ("FR", 45.0),
        ("SR", 315.0),
        ("SL", 225.0),
    ] {
        let radians = degrees.to_radians();
        let speaker = pos2(
            center.x + radius * radians.cos(),
            center.y - radius * radians.sin(),
        );
        painter.circle_filled(speaker, 10.0, border_bright());
        painter.text(
            pos2(
                center.x + (radius + 14.0) * radians.cos(),
                center.y - (radius + 14.0) * radians.sin(),
            ),
            egui::Align2::CENTER_CENTER,
            label,
            style::bold_font(10.0),
            accent(),
        );
    }
    painter.circle_filled(center, 4.0, border_bright());
}

fn paint_wow_flutter(ui: &mut Ui, vinyl: &VinylUi) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, bg_list());
    let y_center = rect.center().y;
    painter.add(egui::Shape::dashed_line(
        &[pos2(rect.left(), y_center), pos2(rect.right(), y_center)],
        Stroke::new(1.0, border()),
        4.0,
        3.0,
    ));
    let last = vinyl.history.last().copied().unwrap_or(1.0);
    painter.text(
        rect.left_top() + vec2(4.0, 8.0),
        egui::Align2::LEFT_CENTER,
        format!("{last:.4}x"),
        FontId::monospace(10.0),
        text_secondary(),
    );
    if !vinyl.enabled {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "désactivé",
            FontId::proportional(12.0),
            border_bright(),
        );
        return;
    }
    let range = (vinyl.wow_amount + vinyl.flutter_amount).max(0.001) * 2.5;
    let scale = rect.height() * 0.4 / range;
    let count = vinyl.history.len();
    let points: Vec<Pos2> = vinyl
        .history
        .iter()
        .enumerate()
        .map(|(index, value)| {
            pos2(
                rect.left() + index as f32 * rect.width() / count as f32,
                (y_center - (value - vinyl.speed) * scale)
                    .clamp(rect.top() + 2.0, rect.bottom() - 2.0),
            )
        })
        .collect();
    if let Some(&last_point) = points.last() {
        painter.add(egui::Shape::line(points, Stroke::new(1.5, accent())));
        painter.circle_filled(last_point, 3.0, accent());
    }
}

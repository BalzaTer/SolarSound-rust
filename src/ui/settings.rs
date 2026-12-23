//! Onglet « Paramètres » : sous-onglets Audio, Raccourcis, Démarrage,
//! Couleurs, Polices, Bibliothèque et Langue, plus la prise en charge des
//! raccourcis clavier configurés.
//!
//! Câblé à la session : barre de lecture, reprise au démarrage, intervalle de
//! sauvegarde, lecture automatique, langue, dossiers de bibliothèque et
//! raccourcis. Local à l'interface pour l'instant : normaliseur, couleurs et
//! polices (ils attendent le moteur / le thème dynamique).

use std::collections::BTreeMap;

use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect, Sense, Stroke, Ui};
use serde_json::Value;

use solarsound::domain::SessionState;

use super::style;
use super::{
    accent, bg, bg_list, bg_secondary, border, border_bright, current_palette,
    gain_to_python_volume, highlight_bg, python_volume_to_gain, set_palette, text_muted,
    text_primary, text_secondary, PlaybackState, SolarSoundApp,
};

// ───────────────────────── Raccourcis : données ─────────────────────────

struct ShortcutAction {
    id: &'static str,
    label: &'static str,
    default: &'static str,
    group: &'static str,
    /// `false` : fonction pas encore migrée (vidéo, CD, recherche de fichiers).
    active: bool,
}

const fn action(
    id: &'static str,
    label: &'static str,
    default: &'static str,
    group: &'static str,
    active: bool,
) -> ShortcutAction {
    ShortcutAction {
        id,
        label,
        default,
        group,
        active,
    }
}

const SHORTCUT_ACTIONS: &[ShortcutAction] = &[
    action("play_pause", "Lecture / Pause", "Space", "Lecture", true),
    action("stop", "Arrêt", "Escape", "Lecture", true),
    action("next", "Morceau suivant", "Right", "Lecture", true),
    action("prev", "Morceau précédent", "Left", "Lecture", true),
    action(
        "seek_fwd_5",
        "Avancer de 5 secondes",
        "Ctrl+Right",
        "Navigation dans le morceau",
        true,
    ),
    action(
        "seek_bwd_5",
        "Reculer de 5 secondes",
        "Ctrl+Left",
        "Navigation dans le morceau",
        true,
    ),
    action(
        "seek_fwd_60",
        "Avancer de 60 secondes",
        "Shift+Right",
        "Navigation dans le morceau",
        true,
    ),
    action(
        "seek_bwd_60",
        "Reculer de 60 secondes",
        "Shift+Left",
        "Navigation dans le morceau",
        true,
    ),
    action("volume_up", "Volume +", "Up", "Volume", true),
    action("volume_down", "Volume −", "Down", "Volume", true),
    action("mute", "Muet", "M", "Volume", true),
    action("fullscreen", "Plein écran (vidéo)", "F", "Vidéo", false),
    action("next_frame", "Image suivante", "Period", "Vidéo", false),
    action("prev_frame", "Image précédente", "Comma", "Vidéo", false),
    action(
        "speed_up",
        "Accélérer la lecture",
        "Ctrl+Up",
        "Vidéo",
        false,
    ),
    action(
        "speed_down",
        "Ralentir la lecture",
        "Ctrl+Down",
        "Vidéo",
        false,
    ),
    action(
        "speed_reset",
        "Vitesse normale (1×)",
        "Ctrl+0",
        "Vidéo",
        false,
    ),
    action("open_file", "Ouvrir un fichier", "Ctrl+O", "Fichiers", true),
    action(
        "open_cd",
        "Ouvrir un CD audio",
        "Ctrl+Shift+D",
        "Fichiers",
        false,
    ),
    action(
        "scan_missing",
        "Rechercher les fichiers manquants",
        "Ctrl+Shift+R",
        "Fichiers",
        false,
    ),
    action("tab_playlist", "Onglet Playlist", "Ctrl+L", "Onglets", true),
    action("tab_video", "Onglet Vidéo", "Ctrl+M", "Onglets", true),
    action(
        "tab_my_playlists",
        "Onglet Mes Playlists",
        "Ctrl+P",
        "Onglets",
        true,
    ),
    action("tab_surround", "Onglet 5.1", "Ctrl+S", "Onglets", true),
    action(
        "tab_equalizer",
        "Onglet Égaliseur",
        "Ctrl+E",
        "Onglets",
        true,
    ),
    action("tab_rotation", "Onglet Rotation", "Ctrl+T", "Onglets", true),
    action("tab_vinyl", "Onglet Vinyle", "Ctrl+I", "Onglets", true),
    action(
        "tab_settings",
        "Onglet Paramètres",
        "Ctrl+Shift+P",
        "Onglets",
        true,
    ),
    action("close", "Quitter", "Ctrl+Q", "Application", true),
];

const SHORTCUT_GROUPS: [&str; 7] = [
    "Lecture",
    "Navigation dans le morceau",
    "Volume",
    "Vidéo",
    "Fichiers",
    "Onglets",
    "Application",
];

/// Nom de touche au format des raccourcis Python (noms portables de Qt).
fn key_name(key: egui::Key) -> Option<String> {
    use egui::Key;
    let name = match key {
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::Space => "Space",
        Key::Escape => "Escape",
        Key::Enter => "Return",
        Key::Tab => "Tab",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Insert => "Insert",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDown",
        Key::Period => "Period",
        Key::Comma => "Comma",
        Key::Minus => "Minus",
        Key::Plus => "Plus",
        Key::Equals => "Equal",
        Key::Slash => "Slash",
        Key::Backslash => "Backslash",
        Key::Semicolon => "Semicolon",
        Key::Colon => "Colon",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Copy | Key::Cut | Key::Paste => return None,
        other => return Some(format!("{other:?}")),
    };
    Some(name.to_owned())
}

#[cfg(test)]
fn name_to_key(name: &str) -> Option<egui::Key> {
    let name = match name {
        "Esc" => "Escape",
        "Enter" => "Return",
        "PageUp" => "PgUp",
        "PageDown" => "PgDown",
        "Del" => "Delete",
        "Ins" => "Insert",
        other => other,
    };
    egui::Key::ALL
        .iter()
        .copied()
        .find(|key| key_name(*key).is_some_and(|candidate| candidate.eq_ignore_ascii_case(name)))
}

fn combo_from_input(modifiers: &egui::Modifiers, key: egui::Key) -> Option<String> {
    let mut parts = Vec::new();
    if modifiers.ctrl {
        parts.push("Ctrl".to_owned());
    }
    if modifiers.alt {
        parts.push("Alt".to_owned());
    }
    if modifiers.shift {
        parts.push("Shift".to_owned());
    }
    parts.push(key_name(key)?);
    Some(parts.join("+"))
}

#[cfg(test)]
fn parse_combo(combo: &str) -> Option<(egui::Modifiers, egui::Key)> {
    let mut modifiers = egui::Modifiers::NONE;
    let mut key = None;
    for part in combo.split('+') {
        match part.trim() {
            "Ctrl" | "Control" => modifiers.ctrl = true,
            "Alt" => modifiers.alt = true,
            "Shift" => modifiers.shift = true,
            "" => {}
            other => key = name_to_key(other),
        }
    }
    key.map(|key| (modifiers, key))
}

fn display_part(part: &str) -> String {
    match part {
        "Space" => "Espace",
        "Escape" | "Esc" => "Échap",
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "Period" => ".",
        "Comma" => ",",
        "Return" | "Enter" => "Entrée",
        "Backspace" => "Retour",
        "Delete" | "Del" => "Suppr",
        "Shift" => "Maj",
        "PgUp" => "Page ↑",
        "PgDown" => "Page ↓",
        "Minus" => "−",
        "Plus" => "+",
        "Equal" => "=",
        "Slash" => "/",
        other => other,
    }
    .to_owned()
}

// ───────────────────────── État ─────────────────────────

struct Conflict {
    action: &'static str,
    combo: String,
    other: &'static str,
}

pub(super) struct SettingsUi {
    sub_tab: usize,
    shortcut_filter: String,
    capturing: Option<&'static str>,
    conflict: Option<Conflict>,
    muted_volume: Option<f32>,
    normalizer_enabled: bool,
    normalizer_power: f32,
    color_preset: String,
    colors: [[u8; 3]; 12],
    color_save_dialog: Option<String>,
    font_family: String,
    font_size: u32,
    mono_family: String,
    mono_size: u32,
}

const COLOR_ROWS: [(&str, &str, [u8; 3]); 12] = [
    ("Arrière-plan principal", "bg_main", [0x0f, 0x0d, 0x0a]),
    (
        "Arrière-plan secondaire",
        "bg_secondary",
        [0x1e, 0x1a, 0x12],
    ),
    ("Arrière-plan liste", "bg_list", [0x0c, 0x0a, 0x07]),
    ("Couleur d'accent", "accent", [0xf5, 0xa6, 0x23]),
    ("Accent foncé", "accent_dark", [0xc4, 0x7d, 0x0a]),
    ("Texte principal", "text_primary", [0xe8, 0xd5, 0xa0]),
    ("Texte secondaire", "text_secondary", [0xa0, 0x80, 0x60]),
    ("Texte atténué", "text_muted", [0x5a, 0x4a, 0x28]),
    ("Bordures", "border", [0x2a, 0x24, 0x16]),
    ("Bordures visibles", "border_bright", [0x3d, 0x34, 0x20]),
    ("Surbrillance", "highlight", [0x2a, 0x20, 0x08]),
    ("Fond des boutons", "btn_bg", [0x1e, 0x1a, 0x12]),
];

const FONT_FAMILIES: [&str; 8] = [
    "Segoe UI",
    "Tahoma",
    "Arial",
    "Calibri",
    "Verdana",
    "Trebuchet MS",
    "Consolas",
    "Courier New",
];

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            sub_tab: 0,
            shortcut_filter: String::new(),
            capturing: None,
            conflict: None,
            muted_volume: None,
            normalizer_enabled: false,
            normalizer_power: 0.5,
            color_preset: "Défaut".to_owned(),
            colors: COLOR_ROWS.map(|(_, _, color)| color),
            color_save_dialog: None,
            font_family: "Segoe UI".to_owned(),
            font_size: 13,
            mono_family: "Consolas".to_owned(),
            mono_size: 11,
        }
    }
}

/// Couleurs de la session (`{"bg_main": "#0f0d0a", …}`) ; une clé absente ou
/// invalide garde la couleur par défaut.
pub(super) fn colors_from_session(value: &Value) -> [[u8; 3]; 12] {
    let mut colors = super::DEFAULT_PALETTE;
    if let Value::Object(entries) = value {
        for (index, (_, key, _)) in COLOR_ROWS.iter().enumerate() {
            if let Some(parsed) = entries
                .get(*key)
                .and_then(Value::as_str)
                .and_then(parse_hex)
            {
                colors[index] = parsed;
            }
        }
    }
    colors
}

fn colors_to_session(colors: &[[u8; 3]; 12]) -> Value {
    let mut entries = serde_json::Map::new();
    for (index, (_, key, _)) in COLOR_ROWS.iter().enumerate() {
        let color = colors[index];
        entries.insert(
            (*key).to_owned(),
            Value::String(format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])),
        );
    }
    Value::Object(entries)
}

/// Nom affiché dans la liste des thèmes pour des couleurs données.
fn preset_name_for(session: &SessionState, colors: &[[u8; 3]; 12]) -> String {
    if *colors == super::DEFAULT_PALETTE {
        return "Défaut".to_owned();
    }
    if let Value::Object(stored) = &session.color_presets {
        for (name, preset) in stored {
            if colors_from_session(&preset.clone()) == *colors {
                return name.clone();
            }
        }
    }
    CUSTOM_PRESET.to_owned()
}

/// Thème modifié à la main, sans préréglage correspondant.
const CUSTOM_PRESET: &str = "Personnalisé";

fn is_builtin_preset(name: &str) -> bool {
    name == "Défaut" || name == CUSTOM_PRESET
}

impl SettingsUi {
    /// Réglages restaurés depuis la session (couleurs, polices).
    pub(super) fn from_session(session: &SessionState) -> Self {
        let fonts = style::FontSettings::from_session(&session.font_cfg);
        let colors = colors_from_session(&session.colors);
        Self {
            color_preset: preset_name_for(session, &colors),
            colors,
            font_family: fonts.family,
            font_size: fonts.size,
            mono_family: fonts.mono_family,
            mono_size: fonts.mono_size,
            ..Self::default()
        }
    }

    pub(super) fn colors(&self) -> [[u8; 3]; 12] {
        self.colors
    }

    pub(super) fn font_settings(&self) -> style::FontSettings {
        style::FontSettings {
            family: self.font_family.clone(),
            size: self.font_size,
            mono_family: self.mono_family.clone(),
            mono_size: self.mono_size,
        }
    }
}

const SUB_TABS: [(&str, &str, &[u8]); 8] = [
    (
        "Audio",
        "settings-audio.svg",
        include_bytes!("../../assets/icons/surround.svg"),
    ),
    (
        "Raccourcis",
        "settings-shortcuts.svg",
        include_bytes!("../../assets/icons/raccourcis.svg"),
    ),
    (
        "Démarrage",
        "settings-startup.svg",
        include_bytes!("../../assets/icons/demarrage.svg"),
    ),
    (
        "Couleurs",
        "settings-colors.svg",
        include_bytes!("../../assets/icons/palette.svg"),
    ),
    (
        "Polices",
        "settings-fonts.svg",
        include_bytes!("../../assets/icons/police.svg"),
    ),
    (
        "Bibliothèque",
        "settings-library.svg",
        include_bytes!("../../assets/icons/dossier.svg"),
    ),
    (
        "Langue",
        "settings-language.svg",
        include_bytes!("../../assets/icons/langue.svg"),
    ),
    (
        "Karaoké",
        "settings-karaoke.svg",
        include_bytes!("../../assets/icons/paroles.svg"),
    ),
];

const MOODS: [&str; 6] = ["Triste", "Motivation", "Focus", "Chill", "Soirée", "Flow"];

fn page<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::none()
        .inner_margin(egui::Margin::symmetric(12.0, 4.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            add_contents(ui)
        })
        .inner
}

fn combo_label(ui: &mut Ui, label: &str) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 28.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(egui::RichText::new(label).size(13.0).color(text_primary()));
        },
    );
}

// ───────────────────────── Implémentation ─────────────────────────

impl SolarSoundApp {
    // --- Raccourcis : données et exécution -------------------------------

    fn shortcut_map(&self) -> BTreeMap<String, String> {
        let mut map: BTreeMap<String, String> = SHORTCUT_ACTIONS
            .iter()
            .map(|action| (action.id.to_owned(), action.default.to_owned()))
            .collect();
        if let Value::Object(stored) = &self.session.shortcuts {
            for (id, value) in stored {
                if let (Some(combo), true) = (value.as_str(), map.contains_key(id)) {
                    map.insert(id.clone(), combo.to_owned());
                }
            }
        }
        map
    }

    fn save_shortcut_map(&mut self, map: &BTreeMap<String, String>) {
        let object: serde_json::Map<String, Value> = map
            .iter()
            .map(|(id, combo)| (id.clone(), Value::String(combo.clone())))
            .collect();
        self.session.shortcuts = Value::Object(object);
        self.mark_session_dirty();
    }

    fn assign_shortcut(&mut self, action_id: &'static str, combo: String) {
        let mut map = self.shortcut_map();
        let other = SHORTCUT_ACTIONS.iter().find(|candidate| {
            candidate.id != action_id && map.get(candidate.id).is_some_and(|c| *c == combo)
        });
        if let Some(other) = other {
            self.settings.conflict = Some(Conflict {
                action: action_id,
                combo,
                other: other.id,
            });
        } else {
            map.insert(action_id.to_owned(), combo);
            self.save_shortcut_map(&map);
            self.settings.conflict = None;
        }
        self.settings.capturing = None;
    }

    pub(super) fn set_volume_setting(&mut self, setting: i64) {
        self.volume = python_volume_to_gain(setting.clamp(0, 125));
        self.mark_session_dirty();
        if let Err(error) = self.player.set_volume(self.volume) {
            self.error_message = Some(format!("impossible de régler le volume : {error}"));
        }
    }

    fn run_shortcut(&mut self, ctx: &egui::Context, action_id: &str, repeat: bool) {
        let seek_by = |app: &mut Self, seconds: f64| {
            if let (Some(duration), true) = (
                app.duration,
                matches!(
                    app.playback_state,
                    PlaybackState::Playing | PlaybackState::Paused
                ),
            ) {
                let target =
                    (app.position.as_secs_f64() + seconds).clamp(0.0, duration.as_secs_f64());
                app.seek_to(std::time::Duration::from_secs_f64(target));
            }
        };
        let volume_by = |app: &mut Self, delta: i64| {
            let current = gain_to_python_volume(app.volume);
            app.muted_clear();
            app.set_volume_setting(current + delta);
        };
        let tab = |app: &mut Self, index: usize| {
            app.selected_tab = index;
            app.mark_session_dirty();
        };
        match action_id {
            "seek_fwd_5" => seek_by(self, 5.0),
            "seek_bwd_5" => seek_by(self, -5.0),
            "seek_fwd_60" => seek_by(self, 60.0),
            "seek_bwd_60" => seek_by(self, -60.0),
            "volume_up" => volume_by(self, 5),
            "volume_down" => volume_by(self, -5),
            _ if repeat => {}
            "play_pause" => self.toggle_playback(),
            "stop" => self.stop_playback(),
            "next" => self.next_track(),
            "prev" => self.previous_track(),
            "mute" => {
                if let Some(previous) = self.settings.muted_volume.take() {
                    self.volume = previous;
                } else {
                    self.settings.muted_volume = Some(self.volume);
                    self.volume = 0.0;
                }
                let _ = self.player.set_volume(self.volume);
            }
            "open_file" => self.open_file_dialog(),
            "tab_playlist" => tab(self, 0),
            "tab_video" => tab(self, 1),
            "tab_my_playlists" => tab(self, 2),
            "tab_surround" => tab(self, 3),
            "tab_equalizer" => tab(self, 4),
            "tab_rotation" => tab(self, 5),
            "tab_vinyl" => tab(self, 6),
            "tab_settings" => tab(self, 7),
            "close" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }

    fn muted_clear(&mut self) {
        self.settings.muted_volume = None;
    }

    /// Exécute les raccourcis configurés (ignorés pendant une saisie).
    /// Applique à l'interface les couleurs et polices choisies dans les
    /// paramètres dès qu'elles changent, et les enregistre dans la session.
    pub(super) fn sync_theme(&mut self, ctx: &egui::Context) {
        let colors = self.settings.colors();
        let fonts = self.settings.font_settings();
        let colors_changed = colors != current_palette();
        let fonts_changed = fonts != self.applied_fonts;
        if !colors_changed && !fonts_changed {
            return;
        }
        if colors_changed {
            set_palette(&colors);
            self.session.colors = colors_to_session(&colors);
        }
        if fonts.family != self.applied_fonts.family
            || fonts.mono_family != self.applied_fonts.mono_family
        {
            style::install_fonts(ctx, &fonts);
        }
        style::apply_theme(ctx, &fonts);
        if fonts_changed {
            self.session.font_cfg = fonts.to_session();
            self.applied_fonts = fonts;
        }
        self.mark_session_dirty();
    }

    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.settings.capturing.is_some() || ctx.wants_keyboard_input() {
            return;
        }
        let events: Vec<(egui::Key, egui::Modifiers, bool)> = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers, *repeat)),
                    _ => None,
                })
                .collect()
        });
        if events.is_empty() {
            return;
        }
        let map = self.shortcut_map();
        for (key, modifiers, repeat) in events {
            let Some(combo) = combo_from_input(&modifiers, key) else {
                continue;
            };
            let Some((id, _)) = map.iter().find(|(_, assigned)| **assigned == combo) else {
                continue;
            };
            let id = id.clone();
            self.run_shortcut(ctx, &id, repeat);
        }
    }

    // --- Onglet principal -------------------------------------------------

    pub(super) fn draw_settings_tab(&mut self, ui: &mut Ui) {
        let mut selected_rect = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (index, (label, name, bytes)) in SUB_TABS.iter().enumerate() {
                let selected = self.settings.sub_tab == index;
                let response =
                    style::paint_tab(ui, label, Some(super::white_image(name, bytes)), selected);
                if selected {
                    selected_rect = Some(response.rect);
                }
                if response.clicked() {
                    self.settings.sub_tab = index;
                }
            }
        });
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(line, 0.0, border());
        if let Some(tab) = selected_rect {
            ui.painter().rect_filled(
                Rect::from_min_max(
                    pos2(tab.left() + 1.0, line.top() - 0.5),
                    pos2(tab.right() - 1.0, line.bottom() + 0.5),
                ),
                0.0,
                bg(),
            );
        }
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        match self.settings.sub_tab {
            0 => self.draw_settings_audio(ui),
            1 => self.draw_settings_shortcuts(ui),
            2 => self.draw_settings_startup(ui),
            3 => self.draw_settings_colors(ui),
            4 => self.draw_settings_fonts(ui),
            5 => self.draw_settings_library(ui),
            6 => self.draw_settings_language(ui),
            _ => self.draw_settings_karaoke(ui),
        }
    }

    fn draw_settings_karaoke(&mut self, ui: &mut Ui) {
        let mut config = self.karaoke.config;
        let mut changed = false;
        let mut open = false;
        egui::ScrollArea::vertical()
            .id_salt("settings-karaoke")
            .show(ui, |ui| {
                page(ui, |ui| {
                    style::group_box(ui, "ANIMATION DU KARAOKÉ", |ui| {
                        changed = super::karaoke::settings_controls(ui, &mut config);
                    });
                    open = ui.button("Voir en plein écran").clicked();
                });
            });
        if changed {
            self.set_karaoke_config(config);
        }
        if open {
            self.open_karaoke(ui.ctx());
        }
    }

    fn draw_settings_audio(&mut self, ui: &mut Ui) {
        let mut progress_style = self.session.progress_style.clone();
        let normalizer = &mut self.settings;
        page(ui, |ui| {
            style::group_box(ui, "SORTIE AUDIO", |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.columns(2, |columns| {
                    combo_label(&mut columns[0], "Périphérique :");
                    let width = columns[1].available_width();
                    egui::ComboBox::from_id_salt("output-device")
                        .width(width)
                        .selected_text("Automatique (5.1 si disponible)")
                        .show_ui(&mut columns[1], |ui| {
                            let _ = ui.selectable_label(true, "Automatique (5.1 si disponible)");
                        });
                });
                ui.columns(2, |columns| {
                    combo_label(&mut columns[0], "Barre de lecture :");
                    let width = columns[1].available_width();
                    let current = match progress_style.as_str() {
                        "intensity" => "Intensité selon le temps",
                        "intensity_centered" => "Intensité centrée et fine",
                        _ => "Classique",
                    };
                    egui::ComboBox::from_id_salt("progress-style")
                        .width(width)
                        .selected_text(current)
                        .show_ui(&mut columns[1], |ui| {
                            for (value, label) in [
                                ("classic", "Classique"),
                                ("intensity", "Intensité selon le temps"),
                                ("intensity_centered", "Intensité centrée et fine"),
                            ] {
                                if ui
                                    .selectable_label(progress_style == value, label)
                                    .clicked()
                                {
                                    progress_style = value.to_owned();
                                }
                            }
                        });
                });
            });
            style::group_box(ui, "NORMALISEUR", |ui| {
                style::checkbox(
                    ui,
                    &mut normalizer.normalizer_enabled,
                    "Activer la normalisation du niveau sonore",
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label("Puissance :");
                    let width = (ui.available_width() - 50.0 - 8.0).max(60.0);
                    ui.add_enabled_ui(normalizer.normalizer_enabled, |ui| {
                        let mut value = normalizer.normalizer_power;
                        if style::slider_h(ui, &mut value, 0.0..=1.0, width, accent(), 4.0)
                            .changed()
                        {
                            normalizer.normalizer_power = (value * 100.0).round() / 100.0;
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!(
                            "{:.0} %",
                            normalizer.normalizer_power * 100.0
                        ))
                        .font(FontId::monospace(12.0))
                        .color(accent()),
                    );
                });
                ui.label(
                    egui::RichText::new(
                        "À 100 %, vise un niveau moyen de -18 dBFS, avec une hausse limitée à +12 dB et les crêtes source plafonnées à -1 dBFS.",
                    )
                    .size(12.0),
                );
            });
        });
        if progress_style != self.session.progress_style {
            self.session.progress_style = progress_style;
            self.mark_session_dirty();
        }
    }

    // --- Raccourcis (éditeur) ---------------------------------------------

    fn draw_settings_shortcuts(&mut self, ui: &mut Ui) {
        // Saisie de la nouvelle combinaison.
        if let Some(action_id) = self.settings.capturing {
            let captured = ui.input(|input| {
                input.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } => combo_from_input(modifiers, *key),
                    _ => None,
                })
            });
            if let Some(combo) = captured {
                self.assign_shortcut(action_id, combo);
            }
            ui.ctx().request_repaint();
        }
        let map = self.shortcut_map();
        let mut start_capture = None;
        let mut reset_one: Option<&'static str> = None;
        let mut clear_one: Option<&'static str> = None;
        let mut reset_all = false;
        let mut cancel_capture = false;
        let mut conflict_choice: Option<u8> = None;

        page(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_sized(
                    [(ui.available_width() - 150.0).max(120.0), 30.0],
                    egui::TextEdit::singleline(&mut self.settings.shortcut_filter)
                        .hint_text("🔍  Rechercher une action ou une touche…")
                        .margin(egui::vec2(8.0, 6.0)),
                );
                if ui
                    .add_sized([140.0, 30.0], egui::Button::new("Réinitialiser tout"))
                    .clicked()
                {
                    reset_all = true;
                }
            });
            ui.label(
                egui::RichText::new(
                    "Cliquez sur une touche pour la modifier, puis appuyez sur la nouvelle combinaison.",
                )
                .size(11.0)
                .color(text_muted()),
            );

            if let Some(conflict) = &self.settings.conflict {
                let label_of = |id: &'static str| -> &'static str {
                    SHORTCUT_ACTIONS
                        .iter()
                        .find(|candidate| candidate.id == id)
                        .map_or(id, |candidate| candidate.label)
                };
                egui::Frame::none()
                    .fill(highlight_bg())
                    .stroke(Stroke::new(1.0, accent()))
                    .rounding(6.0)
                    .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "« {} » est déjà utilisé par « {} ».",
                                combo_display(&conflict.combo),
                                label_of(conflict.other)
                            ))
                            .color(text_primary()),
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Remplacer").clicked() {
                                conflict_choice = Some(0);
                            }
                            if ui.button("Échanger").clicked() {
                                conflict_choice = Some(1);
                            }
                            if ui.button("Annuler").clicked() {
                                conflict_choice = Some(2);
                            }
                        });
                    });
            }

            let filter = self.settings.shortcut_filter.trim().to_lowercase();
            let mut any = false;
            for group in SHORTCUT_GROUPS {
                let rows: Vec<&ShortcutAction> = SHORTCUT_ACTIONS
                    .iter()
                    .filter(|candidate| candidate.group == group)
                    .filter(|candidate| {
                        filter.is_empty()
                            || candidate.label.to_lowercase().contains(&filter)
                            || map
                                .get(candidate.id)
                                .is_some_and(|combo| combo.to_lowercase().contains(&filter))
                    })
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                any = true;
                ui.add_space(6.0);
                style::spaced_label(
                    ui,
                    &group.to_uppercase(),
                    style::bold_font(11.0),
                    accent(),
                    1.5,
                );
                for candidate in rows {
                    let combo = map.get(candidate.id).cloned().unwrap_or_default();
                    let capturing = self.settings.capturing == Some(candidate.id);
                    let modified = combo != candidate.default;
                    let (rect, row_response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
                    if row_response.hovered() || capturing {
                        ui.painter().rect_filled(rect, 6.0, bg_secondary());
                    }
                    // Libellé
                    let label_rect = Rect::from_min_size(
                        rect.min + vec2(10.0, 0.0),
                        vec2((rect.width() * 0.38).min(300.0), rect.height()),
                    );
                    let mut text = candidate.label.to_owned();
                    if !candidate.active {
                        text.push_str("  (bientôt)");
                    }
                    ui.painter().text(
                        pos2(label_rect.left(), rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        FontId::proportional(13.0),
                        if candidate.active {
                            text_primary()
                        } else {
                            text_muted()
                        },
                    );
                    if modified {
                        ui.painter().circle_filled(
                            pos2(rect.left() + 4.0, rect.center().y),
                            2.5,
                            accent(),
                        );
                    }
                    // Boutons à droite
                    let buttons_width = 70.0;
                    let chip_rect = Rect::from_min_max(
                        pos2(label_rect.right() + 8.0, rect.top() + 5.0),
                        pos2(rect.right() - buttons_width - 8.0, rect.bottom() - 5.0),
                    );
                    let chip = ui.interact(
                        chip_rect,
                        egui::Id::new(("shortcut-chip", candidate.id)),
                        Sense::click(),
                    );
                    paint_shortcut_chip(ui, chip_rect, &combo, capturing, chip.hovered());
                    if chip.clicked() {
                        start_capture = Some(candidate.id);
                    }
                    chip.on_hover_text("Cliquer pour modifier");
                    let reset_rect = Rect::from_min_size(
                        pos2(rect.right() - buttons_width, rect.top() + 5.0),
                        vec2(30.0, 28.0),
                    );
                    let clear_rect = Rect::from_min_size(
                        pos2(rect.right() - buttons_width + 34.0, rect.top() + 5.0),
                        vec2(30.0, 28.0),
                    );
                    let capturing_here = capturing;
                    if capturing_here {
                        let cancel_rect = Rect::from_min_max(
                            pos2(reset_rect.left(), reset_rect.top()),
                            pos2(clear_rect.right(), clear_rect.bottom()),
                        );
                        if ui.put(cancel_rect, egui::Button::new("Annuler")).clicked() {
                            cancel_capture = true;
                        }
                    } else {
                        let reset = ui
                            .scope(|ui| {
                                ui.add_enabled_ui(modified, |ui| {
                                    ui.put(reset_rect, egui::Button::new("↺").small())
                                })
                                .inner
                            })
                            .inner;
                        if reset
                            .on_hover_text(format!(
                                "Rétablir la valeur par défaut ({})",
                                combo_display(candidate.default)
                            ))
                            .clicked()
                        {
                            reset_one = Some(candidate.id);
                        }
                        if ui
                            .put(clear_rect, egui::Button::new("✕").small())
                            .on_hover_text("Ne plus assigner de touche")
                            .clicked()
                            && !combo.is_empty()
                        {
                            clear_one = Some(candidate.id);
                        }
                    }
                }
            }
            if !any {
                ui.label(
                    egui::RichText::new("Aucune action ne correspond à la recherche.")
                        .color(text_secondary()),
                );
            }
        });

        if let Some(id) = start_capture {
            self.settings.capturing = Some(id);
            self.settings.conflict = None;
        }
        if cancel_capture {
            self.settings.capturing = None;
        }
        if let Some(id) = reset_one {
            let mut map = self.shortcut_map();
            if let Some(default) = SHORTCUT_ACTIONS.iter().find(|a| a.id == id) {
                map.insert(id.to_owned(), default.default.to_owned());
                self.save_shortcut_map(&map);
            }
        }
        if let Some(id) = clear_one {
            let mut map = self.shortcut_map();
            map.insert(id.to_owned(), String::new());
            self.save_shortcut_map(&map);
        }
        if reset_all {
            let map: BTreeMap<String, String> = SHORTCUT_ACTIONS
                .iter()
                .map(|a| (a.id.to_owned(), a.default.to_owned()))
                .collect();
            self.save_shortcut_map(&map);
            self.settings.conflict = None;
        }
        if let (Some(choice), Some(conflict)) = (conflict_choice, self.settings.conflict.take()) {
            let mut map = self.shortcut_map();
            match choice {
                0 => {
                    map.insert(conflict.other.to_owned(), String::new());
                    map.insert(conflict.action.to_owned(), conflict.combo);
                    self.save_shortcut_map(&map);
                }
                1 => {
                    let previous = map.get(conflict.action).cloned().unwrap_or_default();
                    map.insert(conflict.other.to_owned(), previous);
                    map.insert(conflict.action.to_owned(), conflict.combo);
                    self.save_shortcut_map(&map);
                }
                _ => {}
            }
        }
    }

    // --- Démarrage ----------------------------------------------------------

    fn draw_settings_startup(&mut self, ui: &mut Ui) {
        let mut resume = self.session.resume_position_on_startup;
        let mut interval = self.session.position_save_interval_seconds;
        let mut startup_enabled = self.session.startup_enabled;
        let mut mode = self.session.startup_mode.clone();
        let mut value = self.session.startup_value.clone();
        let playlists: Vec<(String, String)> = self
            .custom_playlists
            .playlists
            .iter()
            .map(|playlist| (playlist.name.clone(), playlist.id.clone()))
            .collect();
        let folders: Vec<(String, String)> = self
            .custom_playlists
            .folders
            .iter()
            .map(|folder| (folder.name.clone(), folder.id.clone()))
            .collect();
        let mut browse = false;
        page(ui, |ui| {
            style::group_box(ui, "À la réouverture de SolarSound", |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                combo_label(ui, "Reprise de la musique en cours :");
                egui::ComboBox::from_id_salt("resume-position")
                    .width(ui.available_width())
                    .selected_text(if resume {
                        "Reprendre à la seconde où je me suis arrêté"
                    } else {
                        "Recommencer au début du morceau"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut resume,
                            true,
                            "Reprendre à la seconde où je me suis arrêté",
                        );
                        ui.selectable_value(&mut resume, false, "Recommencer au début du morceau");
                    });
                combo_label(ui, "Enregistrer la position toutes les :");
                ui.add_sized(
                    [ui.available_width(), 30.0],
                    egui::DragValue::new(&mut interval)
                        .range(1..=300)
                        .suffix(" s"),
                );
            });
            style::checkbox(
                ui,
                &mut startup_enabled,
                "Lancer SolarSound au démarrage de Windows",
            );
            combo_label(ui, "Lecture automatique :");
            let mode_label = |mode: &str| match mode {
                "mood" => "Jouer une humeur",
                "playlist" => "Jouer une playlist",
                "playlist_folder" => "Jouer un dossier de playlists",
                "filesystem_folder" => "Jouer un dossier complet",
                _ => "Ne rien lancer",
            };
            egui::ComboBox::from_id_salt("startup-mode")
                .width(ui.available_width())
                .selected_text(mode_label(&mode))
                .show_ui(ui, |ui| {
                    for candidate in [
                        "none",
                        "mood",
                        "playlist",
                        "playlist_folder",
                        "filesystem_folder",
                    ] {
                        if ui
                            .selectable_label(mode == candidate, mode_label(candidate))
                            .clicked()
                        {
                            mode = candidate.to_owned();
                            value.clear();
                        }
                    }
                });
            let options: Option<Vec<(String, String)>> = match mode.as_str() {
                "mood" => Some(
                    MOODS
                        .iter()
                        .map(|mood| ((*mood).to_owned(), (*mood).to_owned()))
                        .collect(),
                ),
                "playlist" => Some(playlists.clone()),
                "playlist_folder" => Some(folders.clone()),
                _ => None,
            };
            if let Some(options) = options {
                let selected_text = options
                    .iter()
                    .find(|(_, id)| *id == value)
                    .map_or("—", |(name, _)| name.as_str())
                    .to_owned();
                egui::ComboBox::from_id_salt("startup-target")
                    .width(ui.available_width())
                    .selected_text(selected_text)
                    .show_ui(ui, |ui| {
                        for (name, id) in &options {
                            if ui.selectable_label(value == *id, name).clicked() {
                                value = id.clone();
                            }
                        }
                    });
            } else if mode == "filesystem_folder" {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [(ui.available_width() - 110.0).max(100.0), 30.0],
                        egui::TextEdit::singleline(&mut value)
                            .hint_text("Dossier à jouer…")
                            .margin(egui::vec2(8.0, 6.0)),
                    );
                    if ui
                        .add_sized([100.0, 30.0], egui::Button::new("Parcourir…"))
                        .clicked()
                    {
                        browse = true;
                    }
                });
            }
        });
        if browse {
            if let Some(folder) = rfd::FileDialog::new()
                .set_title("Choisir le dossier à jouer")
                .pick_folder()
            {
                value = folder.display().to_string();
            }
        }
        let changed = resume != self.session.resume_position_on_startup
            || interval != self.session.position_save_interval_seconds
            || startup_enabled != self.session.startup_enabled
            || mode != self.session.startup_mode
            || value != self.session.startup_value;
        if changed {
            self.session.resume_position_on_startup = resume;
            self.session.position_save_interval_seconds = interval;
            if startup_enabled != self.session.startup_enabled {
                // Inscrit (ou retire) SolarSound du démarrage de Windows.
                if let Err(error) = solarsound::startup::set_launch_at_startup(startup_enabled) {
                    self.error_message = Some(format!(
                        "impossible de modifier le démarrage automatique : {error}"
                    ));
                    startup_enabled = self.session.startup_enabled;
                }
            }
            self.session.startup_enabled = startup_enabled;
            self.session.startup_mode = mode;
            self.session.startup_value = value;
            self.mark_session_dirty();
        }
    }

    // --- Couleurs -------------------------------------------------------------

    fn color_presets(&self) -> Vec<(String, [[u8; 3]; 12])> {
        let mut presets = vec![("Défaut".to_owned(), COLOR_ROWS.map(|(_, _, color)| color))];
        if let Value::Object(stored) = &self.session.color_presets {
            for (name, value) in stored {
                let mut colors = COLOR_ROWS.map(|(_, _, color)| color);
                if let Value::Object(entries) = value {
                    for (index, (_, key, _)) in COLOR_ROWS.iter().enumerate() {
                        if let Some(parsed) = entries
                            .get(*key)
                            .and_then(Value::as_str)
                            .and_then(parse_hex)
                        {
                            colors[index] = parsed;
                        }
                    }
                }
                presets.push((name.clone(), colors));
            }
        }
        presets
    }

    fn draw_settings_colors(&mut self, ui: &mut Ui) {
        let presets = self.color_presets();
        let mut apply = None;
        let mut save_as = false;
        let mut save_current = false;
        let mut delete_current = false;
        let state = &mut self.settings;
        let current_preset = state.color_preset.clone();
        page(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let buttons = 80.0 + 85.0 + 125.0 + 85.0 + 4.0 * 8.0 + 24.0;
                egui::ComboBox::from_id_salt("color-preset")
                    .width((ui.available_width() - buttons).max(120.0))
                    .selected_text(current_preset.clone())
                    .show_ui(ui, |ui| {
                        for (name, _) in &presets {
                            if ui.selectable_label(current_preset == *name, name).clicked() {
                                apply = Some(name.clone());
                            }
                        }
                    });
                if ui.button("Appliquer").clicked() {
                    apply = Some(current_preset.clone());
                }
                if ui
                    .add_enabled(
                        !is_builtin_preset(&current_preset),
                        egui::Button::new("Enregistrer"),
                    )
                    .clicked()
                {
                    save_current = true;
                }
                if ui.button("Enregistrer sous…").clicked() {
                    save_as = true;
                }
                if ui
                    .add_enabled(
                        !is_builtin_preset(&current_preset),
                        egui::Button::new("Supprimer"),
                    )
                    .clicked()
                {
                    delete_current = true;
                }
            });
            ui.add_space(4.0);
            for (index, (label, _, _)) in COLOR_ROWS.iter().enumerate() {
                ui.horizontal(|ui| {
                    let (label_rect, _) = ui.allocate_exact_size(
                        vec2(ui.available_width() * 0.48, 30.0),
                        Sense::hover(),
                    );
                    ui.painter().text(
                        pos2(label_rect.left() + 8.0, label_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        *label,
                        FontId::proportional(12.0),
                        text_primary(),
                    );
                    ui.color_edit_button_srgb(&mut state.colors[index]);
                    let color = state.colors[index];
                    ui.label(
                        egui::RichText::new(format!(
                            "#{:02x}{:02x}{:02x}",
                            color[0], color[1], color[2]
                        ))
                        .font(FontId::monospace(10.0))
                        .color(text_secondary()),
                    );
                });
            }
        });
        if let Some(name) = apply {
            if let Some((_, colors)) = presets.iter().find(|(preset, _)| *preset == name) {
                self.settings.colors = *colors;
            }
            self.settings.color_preset = name;
        }
        if save_as {
            self.settings.color_save_dialog = Some(String::new());
        }
        if save_current {
            self.store_color_preset(&current_preset);
        }
        if delete_current {
            if let Value::Object(stored) = &mut self.session.color_presets {
                stored.remove(&current_preset);
            }
            self.settings.color_preset = "Défaut".to_owned();
            self.mark_session_dirty();
        }
        if let Some(mut name) = self.settings.color_save_dialog.clone() {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("Enregistrer le thème")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    ui.label("Nom du thème :");
                    ui.text_edit_singleline(&mut name);
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            confirm = true;
                        }
                        if ui.button("Annuler").clicked() {
                            cancel = true;
                        }
                    });
                });
            if confirm && !name.trim().is_empty() && !is_builtin_preset(name.trim()) {
                let name = name.trim().to_owned();
                self.store_color_preset(&name);
                self.settings.color_preset = name;
                self.settings.color_save_dialog = None;
            } else if cancel {
                self.settings.color_save_dialog = None;
            } else {
                self.settings.color_save_dialog = Some(name);
            }
        }
    }

    fn store_color_preset(&mut self, name: &str) {
        let mut entry = serde_json::Map::new();
        for (index, (_, key, _)) in COLOR_ROWS.iter().enumerate() {
            let color = self.settings.colors[index];
            entry.insert(
                (*key).to_owned(),
                Value::String(format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])),
            );
        }
        if !self.session.color_presets.is_object() {
            self.session.color_presets = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(stored) = &mut self.session.color_presets {
            stored.insert(name.to_owned(), Value::Object(entry));
        }
        self.mark_session_dirty();
    }

    // --- Polices -----------------------------------------------------------------

    fn draw_settings_fonts(&mut self, ui: &mut Ui) {
        let state = &mut self.settings;
        page(ui, |ui| {
            for (title, is_mono) in [
                ("POLICE PRINCIPALE", false),
                ("POLICE MONOSPACE (temps, données)", true),
            ] {
                style::group_box(ui, title, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let (family, size) = if is_mono {
                        (&mut state.mono_family, &mut state.mono_size)
                    } else {
                        (&mut state.font_family, &mut state.font_size)
                    };
                    ui.columns(2, |columns| {
                        combo_label(&mut columns[0], "Famille :");
                        let width = columns[1].available_width();
                        egui::ComboBox::from_id_salt(("font-family", is_mono))
                            .width(width)
                            .selected_text(family.clone())
                            .show_ui(&mut columns[1], |ui| {
                                for candidate in FONT_FAMILIES {
                                    ui.selectable_value(family, candidate.to_owned(), candidate);
                                }
                            });
                    });
                    ui.columns(2, |columns| {
                        combo_label(&mut columns[0], "Taille :");
                        let width = columns[1].available_width();
                        columns[1]
                            .add_sized([width, 28.0], egui::DragValue::new(size).range(8..=28));
                    });
                    let preview = if is_mono {
                        "0:00:00.000   44100 Hz   5.1   1.00x"
                    } else {
                        "AaBbCcDd 123 — SolarSound"
                    };
                    egui::Frame::none()
                        .fill(bg_secondary())
                        .rounding(6.0)
                        .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                egui::RichText::new(preview)
                                    .size(*size as f32)
                                    .color(if is_mono { text_secondary() } else { accent() }),
                            );
                        });
                });
            }
            if ui
                .add_sized(
                    [ui.available_width(), 30.0],
                    egui::Button::new("Polices par défaut"),
                )
                .clicked()
            {
                state.font_family = "Segoe UI".to_owned();
                state.font_size = 13;
                state.mono_family = "Consolas".to_owned();
                state.mono_size = 11;
            }
        });
    }

    // --- Bibliothèque ------------------------------------------------------------

    fn draw_settings_library(&mut self, ui: &mut Ui) {
        let mut select_folder = None;
        let mut add_folder = false;
        let mut remove_folder = false;
        let mut refresh = false;
        let mut cancel = false;
        page(ui, |ui| {
            style::group_box(ui, "DOSSIERS DE MUSIQUE", |ui| {
                ui.label(
                    egui::RichText::new(
                        "Ces dossiers sont utilisés pour élargir la recherche aux fichiers non encore ajoutés à une playlist, et pour retrouver les pistes déplacées ou renommées depuis l'onglet \"Mes Playlists\".",
                    )
                    .size(11.0)
                    .color(text_secondary()),
                );
                egui::Frame::none()
                    .fill(bg_list())
                    .stroke(Stroke::new(1.0, border()))
                    .rounding(8.0)
                    .show(ui, |ui| {
                        ui.set_min_size(vec2(ui.available_width(), 200.0));
                        ui.spacing_mut().item_spacing.y = 0.0;
                        egui::ScrollArea::vertical()
                            .max_height(200.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for (index, folder) in self.library_folders.iter().enumerate() {
                                    let selected = self.selected_library_folder == Some(index);
                                    let (rect, response) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 32.0),
                                        Sense::click(),
                                    );
                                    if selected {
                                        ui.painter().rect_filled(rect, 0.0, highlight_bg());
                                    } else if response.hovered() {
                                        ui.painter().rect_filled(rect, 0.0, bg_secondary());
                                    }
                                    ui.painter().hline(
                                        rect.x_range(),
                                        rect.bottom() - 0.5,
                                        Stroke::new(1.0, bg_secondary()),
                                    );
                                    ui.painter().text(
                                        pos2(rect.left() + 14.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        folder.display().to_string(),
                                        FontId::proportional(13.0),
                                        if selected { accent() } else { text_primary() },
                                    );
                                    if response.clicked() {
                                        select_folder = Some(index);
                                    }
                                }
                            });
                    });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let idle = self.library_scan.is_none();
                    let button_width = (ui.available_width() - 40.0 - 3.0 * 8.0) / 3.0;
                    if ui
                        .add_enabled(
                            idle,
                            egui::Button::new("＋  Ajouter un dossier")
                                .min_size(vec2(button_width, 30.0)),
                        )
                        .clicked()
                    {
                        add_folder = true;
                    }
                    if ui
                        .add_enabled(
                            idle && self.selected_library_folder.is_some(),
                            egui::Button::new("−  Retirer").min_size(vec2(button_width, 30.0)),
                        )
                        .clicked()
                    {
                        remove_folder = true;
                    }
                    ui.add_enabled(
                        false,
                        egui::Button::new("Analyser et inscrire les BPM")
                            .min_size(vec2(button_width, 30.0)),
                    )
                    .on_disabled_hover_text("Analyse des BPM : pas encore migrée");
                    if ui
                        .add_enabled(
                            idle && !self.library_folders.is_empty(),
                            egui::Button::new("⟳").min_size(vec2(32.0, 30.0)),
                        )
                        .on_hover_text("Rafraîchir l'index")
                        .clicked()
                    {
                        refresh = true;
                    }
                });
                if let Some(scan) = &self.library_scan {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(&scan.progress);
                        if ui
                            .add_enabled(
                                !scan.cancel_requested,
                                egui::Button::new(if scan.cancel_requested {
                                    "Annulation…"
                                } else {
                                    "Annuler"
                                }),
                            )
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                }
                if let Some(feedback) = &self.library_scan_feedback {
                    let (summary, details) = feedback
                        .split_once(" Détails : ")
                        .unwrap_or((feedback.as_str(), ""));
                    let failed = summary.starts_with("Échec")
                        || (summary.contains("erreur(s).") && !summary.contains("0 erreur(s)."));
                    ui.label(egui::RichText::new(summary).color(if failed {
                        Color32::from_rgb(255, 155, 125)
                    } else {
                        text_secondary()
                    }));
                    if !details.is_empty() {
                        ui.collapsing("Détails de l'indexation", |ui| {
                            ui.label(details);
                        });
                    }
                }
            });
        });
        if let Some(index) = select_folder {
            self.selected_library_folder = Some(index);
        }
        if add_folder {
            self.add_library_folder();
        }
        if remove_folder {
            self.remove_selected_library_folder();
        }
        if refresh {
            self.start_library_index_scan();
        }
        if cancel {
            self.cancel_library_index_scan();
        }
    }

    // --- Langue ---------------------------------------------------------------------

    fn draw_settings_language(&mut self, ui: &mut Ui) {
        let mut language = self.session.language.clone();
        page(ui, |ui| {
            ui.horizontal(|ui| {
                combo_label(ui, "Langue de l'interface :");
                egui::ComboBox::from_id_salt("ui-language")
                    .selected_text(if language == "en" {
                        "English"
                    } else {
                        "Français"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut language, "fr".to_owned(), "Français");
                        ui.selectable_value(&mut language, "en".to_owned(), "English");
                    });
            });
            ui.label(
                egui::RichText::new("Certains textes ne changeront qu'au prochain redémarrage.")
                    .size(11.0)
                    .color(Color32::from_rgb(130, 130, 170)),
            );
        });
        if language != self.session.language {
            self.session.language = language;
            self.mark_session_dirty();
        }
    }
}

// ───────────────────────── Aides de dessin ─────────────────────────

fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

fn combo_display(combo: &str) -> String {
    if combo.is_empty() {
        return "Non assigné".to_owned();
    }
    combo
        .split('+')
        .map(display_part)
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Touche(s) affichée(s) comme des « keycaps ».
fn paint_shortcut_chip(ui: &Ui, rect: Rect, combo: &str, capturing: bool, hovered: bool) {
    let painter = ui.painter();
    let stroke = if capturing || hovered {
        accent()
    } else {
        border_bright()
    };
    painter.rect_filled(
        rect,
        6.0,
        if capturing {
            highlight_bg()
        } else {
            bg_secondary()
        },
    );
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, stroke));
    if capturing {
        let dots = ".".repeat(((ui.input(|input| input.time) * 2.0) as usize % 3) + 1);
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("Appuyez sur la combinaison{dots}"),
            FontId::proportional(12.0),
            accent(),
        );
        return;
    }
    if combo.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Non assigné",
            FontId::proportional(12.0),
            text_muted(),
        );
        return;
    }
    let parts: Vec<String> = combo.split('+').map(display_part).collect();
    let font = FontId::proportional(12.0);
    let caps: Vec<_> = parts
        .iter()
        .map(|part| painter.layout_no_wrap(part.clone(), font.clone(), text_primary()))
        .collect();
    let total: f32 = caps.iter().map(|g| g.size().x + 16.0).sum::<f32>()
        + (caps.len().saturating_sub(1)) as f32 * 14.0;
    let mut x = rect.center().x - total / 2.0;
    for (index, galley) in caps.into_iter().enumerate() {
        let width = galley.size().x + 16.0;
        let cap = Rect::from_min_size(pos2(x, rect.center().y - 11.0), vec2(width, 22.0));
        painter.rect_filled(cap, 4.0, bg_list());
        painter.rect_stroke(cap, 4.0, Stroke::new(1.0, border_bright()));
        painter.galley(
            pos2(cap.left() + 8.0, cap.center().y - galley.size().y / 2.0),
            galley,
            text_primary(),
        );
        x += width;
        if index + 1 < parts.len() {
            painter.text(
                pos2(x + 7.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                "+",
                FontId::proportional(11.0),
                text_muted(),
            );
            x += 14.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_rows_default_to_the_default_palette() {
        for (index, (_, _, color)) in COLOR_ROWS.iter().enumerate() {
            assert_eq!(
                *color,
                super::super::DEFAULT_PALETTE[index],
                "ligne {index}"
            );
        }
    }

    #[test]
    fn colors_round_trip_through_the_session_with_python_keys() {
        let mut colors = super::super::DEFAULT_PALETTE;
        colors[3] = [0x12, 0xab, 0xef];
        let stored = colors_to_session(&colors);
        assert_eq!(stored["accent"], "#12abef");
        assert_eq!(stored["bg_main"], "#0f0d0a");
        assert_eq!(colors_from_session(&stored), colors);
        // Session vide ou valeurs invalides : couleurs par défaut.
        assert_eq!(
            colors_from_session(&serde_json::json!({})),
            super::super::DEFAULT_PALETTE
        );
        assert_eq!(
            colors_from_session(&serde_json::json!({"accent": "rouge", "text_primary": 3})),
            super::super::DEFAULT_PALETTE
        );
    }

    #[test]
    fn current_colors_select_the_matching_preset() {
        let mut session = SessionState::default();
        let mut sunset = super::super::DEFAULT_PALETTE;
        sunset[3] = [255, 80, 40];
        session.color_presets =
            serde_json::json!({ "Coucher de soleil": colors_to_session(&sunset) });
        assert_eq!(
            preset_name_for(&session, &super::super::DEFAULT_PALETTE),
            "Défaut"
        );
        assert_eq!(preset_name_for(&session, &sunset), "Coucher de soleil");
        let mut other = sunset;
        other[0] = [1, 2, 3];
        assert_eq!(preset_name_for(&session, &other), CUSTOM_PRESET);
        assert!(is_builtin_preset(CUSTOM_PRESET) && !is_builtin_preset("Coucher de soleil"));
    }

    #[test]
    fn font_settings_round_trip_and_stay_in_range() {
        let fonts = style::FontSettings {
            family: "Calibri".to_owned(),
            size: 15,
            mono_family: "Courier New".to_owned(),
            mono_size: 10,
        };
        assert_eq!(
            style::FontSettings::from_session(&fonts.to_session()),
            fonts
        );
        assert_eq!(
            style::FontSettings::from_session(&serde_json::json!({})),
            style::FontSettings::default()
        );
        let clamped =
            style::FontSettings::from_session(&serde_json::json!({"size": 500, "mono_size": 1}));
        assert_eq!((clamped.size, clamped.mono_size), (28, 8));
    }

    #[test]
    fn combos_round_trip_with_python_names() {
        for action in SHORTCUT_ACTIONS {
            let (modifiers, key) = parse_combo(action.default)
                .unwrap_or_else(|| panic!("{} non analysable", action.default));
            assert_eq!(
                combo_from_input(&modifiers, key).as_deref(),
                Some(action.default),
                "{}",
                action.id
            );
        }
    }

    #[test]
    fn default_shortcuts_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for action in SHORTCUT_ACTIONS {
            assert!(seen.insert(action.default), "doublon : {}", action.default);
        }
    }
}

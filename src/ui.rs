use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use eframe::egui;
use solarsound::player::{PlaybackState, PlayerController, PlayerEvent};

const BG: egui::Color32 = egui::Color32::from_rgb(15, 13, 10);
const BG_LIST: egui::Color32 = egui::Color32::from_rgb(12, 10, 7);
const BG_SECONDARY: egui::Color32 = egui::Color32::from_rgb(30, 26, 18);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(245, 166, 35);
const ACCENT_BRIGHT: egui::Color32 = egui::Color32::from_rgb(245, 200, 66);
const TEXT: egui::Color32 = egui::Color32::from_rgb(232, 213, 160);
const TEXT_SECONDARY: egui::Color32 = egui::Color32::from_rgb(160, 128, 96);
const TEXT_MUTED: egui::Color32 = egui::Color32::from_rgb(90, 74, 40);
const BORDER: egui::Color32 = egui::Color32::from_rgb(42, 36, 22);
const BORDER_BRIGHT: egui::Color32 = egui::Color32::from_rgb(61, 52, 32);
const TABS: [(&str, &str, &[u8]); 8] = [
    (
        "Playlist",
        "playlist.svg",
        include_bytes!("../assets/icons/playlist.svg"),
    ),
    (
        "Vidéo",
        "video.svg",
        include_bytes!("../assets/icons/video.svg"),
    ),
    (
        "Mes Playlists",
        "mesplaylists.svg",
        include_bytes!("../assets/icons/mesplaylists.svg"),
    ),
    (
        "5.1",
        "surround.svg",
        include_bytes!("../assets/icons/surround.svg"),
    ),
    (
        "Égaliseur",
        "egaliseur.svg",
        include_bytes!("../assets/icons/egaliseur.svg"),
    ),
    (
        "Rotation",
        "rotation.svg",
        include_bytes!("../assets/icons/rotation.svg"),
    ),
    (
        "Vinyle",
        "vinyle.svg",
        include_bytes!("../assets/icons/vinyle.svg"),
    ),
    (
        "Paramètres",
        "parametres.svg",
        include_bytes!("../assets/icons/parametres.svg"),
    ),
];
const AUDIO_EXTENSIONS: [&str; 6] = ["wav", "aiff", "aif", "flac", "mp3", "ogg"];

pub struct SolarSoundApp {
    player: PlayerController,
    playlist: Vec<PathBuf>,
    selected_index: Option<usize>,
    current_index: Option<usize>,
    playback_state: PlaybackState,
    position: Duration,
    volume: f32,
    error_message: Option<String>,
    selected_tab: usize,
    search_text: String,
    logo: egui::TextureHandle,
    animation_phase: f32,
}

pub fn window_icon() -> io::Result<egui::IconData> {
    let image = image::imageops::resize(
        &load_logo_image()?,
        256,
        256,
        image::imageops::FilterType::Lanczos3,
    );
    Ok(egui::IconData {
        rgba: image.into_raw(),
        width: 256,
        height: 256,
    })
}

fn load_logo_image() -> io::Result<image::RgbaImage> {
    image::load_from_memory(include_bytes!("../assets/Logo.png"))
        .map(|image| image.to_rgba8())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

impl SolarSoundApp {
    pub fn new(context: &eframe::CreationContext<'_>) -> io::Result<Self> {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.extreme_bg_color = BG_LIST;
        visuals.faint_bg_color = BG_SECONDARY;
        visuals.selection.bg_fill = egui::Color32::from_rgb(42, 32, 8);
        visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
        visuals.widgets.inactive.bg_fill = BG_SECONDARY;
        visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(42, 36, 22);
        visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
        visuals.widgets.active.bg_fill = ACCENT;
        visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, BG);
        visuals.widgets.noninteractive.bg_fill = BG;
        visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
        visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
        context.egui_ctx.set_visuals(visuals);
        context.egui_ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        });
        egui_extras::install_image_loaders(&context.egui_ctx);

        let logo_image = load_logo_image()?;
        let logo_size = [logo_image.width() as usize, logo_image.height() as usize];
        let logo = context.egui_ctx.load_texture(
            "solarsound-logo",
            egui::ColorImage::from_rgba_unmultiplied(logo_size, logo_image.as_raw()),
            egui::TextureOptions::LINEAR,
        );

        Ok(Self {
            player: PlayerController::new()?,
            playlist: Vec::new(),
            selected_index: None,
            current_index: None,
            playback_state: PlaybackState::Stopped,
            position: Duration::ZERO,
            volume: 1.0,
            error_message: None,
            selected_tab: 0,
            search_text: String::new(),
            logo,
            animation_phase: 0.0,
        })
    }

    fn receive_player_events(&mut self) {
        loop {
            match self.player.try_recv_event() {
                Ok(PlayerEvent::StateChanged(state)) => {
                    self.playback_state = state;
                    if matches!(state, PlaybackState::Stopped | PlaybackState::Finished) {
                        self.position = Duration::ZERO;
                    }
                }
                Ok(PlayerEvent::Position(position)) => self.position = position,
                Ok(PlayerEvent::Error(message)) => self.error_message = Some(message),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.error_message =
                        Some("le thread du lecteur audio ne répond plus".to_owned());
                    self.playback_state = PlaybackState::Stopped;
                    break;
                }
            }
        }
    }

    fn add_files(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let first_new_index = self.playlist.len();
        self.playlist.extend(paths);
        if self.selected_index.is_none() && self.playlist.len() > first_new_index {
            self.selected_index = Some(first_new_index);
        }
        self.error_message = None;
    }

    fn open_file_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Fichiers audio", &AUDIO_EXTENSIONS)
            .pick_files()
        {
            self.add_files(paths);
        }
    }

    fn open_folder_dialog(&mut self) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            match collect_audio_files(&folder) {
                Ok(paths) => self.add_files(paths),
                Err(error) => {
                    self.error_message = Some(format!("impossible de lire le dossier : {error}"))
                }
            }
        }
    }

    fn play_index(&mut self, index: usize) {
        let Some(path) = self.playlist.get(index).cloned() else {
            return;
        };
        self.selected_index = Some(index);
        self.current_index = Some(index);
        self.playback_state = PlaybackState::Loading;
        self.position = Duration::ZERO;
        self.error_message = None;
        if let Err(error) = self.player.play_file(path) {
            self.playback_state = PlaybackState::Stopped;
            self.error_message = Some(format!(
                "impossible d’envoyer la commande de lecture : {error}"
            ));
        }
    }

    fn toggle_playback(&mut self) {
        let result = match self.playback_state {
            PlaybackState::Playing => self.player.pause(),
            PlaybackState::Paused => self.player.resume(),
            PlaybackState::Loading => return,
            PlaybackState::Stopped | PlaybackState::Finished => {
                if let Some(index) = self.selected_index.or(self.current_index) {
                    self.play_index(index);
                }
                return;
            }
        };
        if let Err(error) = result {
            self.error_message = Some(format!("commande de lecture impossible : {error}"));
        }
    }

    fn stop_playback(&mut self) {
        if let Err(error) = self.player.stop() {
            self.error_message = Some(format!("impossible d’arrêter le lecteur : {error}"));
        }
        self.playback_state = PlaybackState::Stopped;
        self.position = Duration::ZERO;
    }

    fn previous_track(&mut self) {
        if let Some(index) = previous_playlist_index(self.current_index, self.selected_index) {
            self.play_index(index);
        }
    }

    fn next_track(&mut self) {
        if let Some(index) =
            next_playlist_index(self.current_index, self.selected_index, self.playlist.len())
        {
            self.play_index(index);
        }
    }

    fn remove_track(&mut self, index: usize) {
        if index >= self.playlist.len() {
            return;
        }
        if self.current_index == Some(index) {
            self.stop_playback();
            self.current_index = None;
        } else if let Some(current) = self.current_index.as_mut() {
            if *current > index {
                *current -= 1;
            }
        }
        if self.selected_index == Some(index) {
            self.selected_index = None;
        } else if let Some(selected) = self.selected_index.as_mut() {
            if *selected > index {
                *selected -= 1;
            }
        }
        self.playlist.remove(index);
        if self.selected_index.is_none() && !self.playlist.is_empty() {
            self.selected_index = Some(index.min(self.playlist.len() - 1));
        }
    }

    fn clear_playlist(&mut self) {
        if self.current_index.is_some() {
            self.stop_playback();
        }
        self.playlist.clear();
        self.selected_index = None;
        self.current_index = None;
        self.position = Duration::ZERO;
    }

    fn current_title(&self) -> String {
        self.current_index
            .or(self.selected_index)
            .and_then(|index| self.playlist.get(index))
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Aucun morceau".to_owned())
    }

    fn next_title(&self) -> String {
        next_playlist_index(self.current_index, self.selected_index, self.playlist.len())
            .and_then(|index| self.playlist.get(index))
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Aucun morceau".to_owned())
    }

    fn draw_menu_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.menu_button("Fichier", |ui| {
                if ui.button("Ouvrir des fichiers…").clicked() {
                    self.open_file_dialog();
                    ui.close_menu();
                }
                if ui.button("Ajouter un dossier…").clicked() {
                    self.open_folder_dialog();
                    ui.close_menu();
                }
                ui.separator();
                ui.label("Quitter : fermer la fenêtre");
            });
            ui.menu_button("Lecture", |ui| {
                if ui.button("Lecture / Pause").clicked() {
                    self.toggle_playback();
                    ui.close_menu();
                }
                if ui.button("Stop").clicked() {
                    self.stop_playback();
                    ui.close_menu();
                }
                let _ = icon_text_button(
                    ui,
                    "aleatoire.svg",
                    include_bytes!("../assets/icons/aleatoire.svg"),
                    "Lecture aléatoire",
                    16.0,
                    false,
                );
            });
            ui.menu_button("Affichage", |ui| {
                ui.label("Animation solaire");
                ui.label("Interface sombre");
            });
            ui.menu_button("À propos", |ui| {
                ui.horizontal(|ui| {
                    let _ = ui.add(svg_image(
                        "icone.svg",
                        include_bytes!("../assets/icons/icone.svg"),
                        24.0,
                        ACCENT,
                    ));
                    ui.vertical(|ui| {
                        ui.label("SolarSound — lecteur audio 5.1");
                        ui.label("Version Rust");
                    });
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_sized(
                    [300.0, 26.0],
                    egui::TextEdit::singleline(&mut self.search_text)
                        .hint_text("Rechercher pistes, albums, artistes…"),
                );
                ui.add(svg_image(
                    "loupe.svg",
                    include_bytes!("../assets/icons/loupe.svg"),
                    16.0,
                    ACCENT,
                ));
            });
        });
        ui.separator();
    }

    fn draw_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.image((self.logo.id(), egui::vec2(34.0, 34.0)));
            ui.label(
                egui::RichText::new("SOLAR")
                    .size(25.0)
                    .strong()
                    .color(ACCENT),
            );
            ui.label(egui::RichText::new("SOUND").size(25.0).color(TEXT));
            ui.label(
                egui::RichText::new("LECTEUR 5.1")
                    .size(10.0)
                    .color(TEXT_MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new("●  STÉRÉO").small().color(TEXT_MUTED));
            });
        });
    }

    fn draw_track_area(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (cover_rect, _) =
                ui.allocate_exact_size(egui::vec2(80.0, 80.0), egui::Sense::hover());
            ui.put(
                cover_rect,
                svg_image(
                    "defaultcover.svg",
                    include_bytes!("../assets/icons/defaultcover.svg"),
                    80.0,
                    TEXT_MUTED,
                ),
            );
            ui.vertical(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(self.current_title())
                        .size(17.0)
                        .strong()
                        .color(ACCENT_BRIGHT),
                );
                ui.label(egui::RichText::new("—").color(TEXT_SECONDARY));
                ui.label(egui::RichText::new(" ").small().color(TEXT_MUTED));
            });
            ui.add_space(4.0);
            self.draw_visualizer(ui);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new("VOL").size(10.0).color(TEXT_MUTED));
                let mut volume = self.volume;
                if ui
                    .add_sized(
                        [22.0, 60.0],
                        egui::Slider::new(&mut volume, 0.0..=1.0)
                            .vertical()
                            .show_value(false),
                    )
                    .changed()
                {
                    self.volume = volume;
                    if let Err(error) = self.player.set_volume(volume) {
                        self.error_message =
                            Some(format!("impossible de régler le volume : {error}"));
                    }
                }
                ui.label(
                    egui::RichText::new(format!("{:.0}%", self.volume * 100.0))
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                );
            });
        });
    }

    fn draw_visualizer(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(80.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 88.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 24.0, egui::Color32::from_rgb(20, 17, 10));
        let bars = 56;
        let spacing = rect.width() / bars as f32;
        for index in 0..bars {
            let wave = ((self.animation_phase + index as f32 * 0.19).sin() * 0.5 + 0.5)
                * if self.playback_state == PlaybackState::Playing {
                    0.76
                } else {
                    0.2
                };
            let height = 8.0 + wave * (rect.height() * 0.72);
            let x = rect.left() + index as f32 * spacing;
            let bar = egui::Rect::from_min_size(
                egui::pos2(x + 1.0, rect.center().y - height * 0.5),
                egui::vec2((spacing - 2.0).max(1.0), height),
            );
            painter.rect_filled(bar, 2.0, ACCENT.gamma_multiply(0.35 + wave * 0.65));
        }
        if response.secondary_clicked() {
            self.animation_phase = 0.0;
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        self.animation_phase = (self.animation_phase + 0.045) % std::f32::consts::TAU;
    }

    fn draw_progress(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format_duration(self.position))
                    .monospace()
                    .size(11.0)
                    .color(TEXT_SECONDARY),
            );
            let bar_width = (ui.available_width() - 62.0).max(30.0);
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(bar_width, 8.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 4.0, BG_SECONDARY);
            ui.label(
                egui::RichText::new("0:00")
                    .monospace()
                    .size(11.0)
                    .color(TEXT_SECONDARY),
            );
        });
    }

    fn draw_transport(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            icon_button(
                ui,
                "boucle.svg",
                include_bytes!("../assets/icons/boucle.svg"),
                18.0,
                "Boucle sur toute la liste",
                false,
            );
            icon_button(
                ui,
                "sequential.svg",
                include_bytes!("../assets/icons/sequential.svg"),
                18.0,
                "Lecture séquentielle",
                false,
            );
            icon_button(
                ui,
                "heart.svg",
                include_bytes!("../assets/icons/heart.svg"),
                18.0,
                "Coups de coeur",
                false,
            );

            let center_width = 190.0;
            let preview_width = 290.0;
            ui.add_space(((ui.available_width() - center_width - preview_width).max(0.0)) / 2.0);

            if icon_button(
                ui,
                "preview.svg",
                include_bytes!("../assets/icons/preview.svg"),
                22.0,
                "Morceau précédent",
                previous_playlist_index(self.current_index, self.selected_index).is_some(),
            )
            .clicked()
            {
                self.previous_track();
            }
            let (play_filename, play_bytes) = if self.playback_state == PlaybackState::Playing {
                (
                    "pause.svg",
                    include_bytes!("../assets/icons/pause.svg").as_slice(),
                )
            } else {
                (
                    "play.svg",
                    include_bytes!("../assets/icons/play.svg").as_slice(),
                )
            };
            if ui
                .add_enabled(
                    !self.playlist.is_empty() && self.playback_state != PlaybackState::Loading,
                    egui::Button::image(svg_image(
                        play_filename,
                        play_bytes,
                        24.0,
                        egui::Color32::WHITE,
                    ))
                    .fill(ACCENT)
                    .rounding(24.0)
                    .min_size(egui::vec2(48.0, 48.0)),
                )
                .on_hover_text("Lecture / Pause")
                .clicked()
            {
                self.toggle_playback();
            }
            if icon_button(
                ui,
                "stop.svg",
                include_bytes!("../assets/icons/stop.svg"),
                22.0,
                "Arrêter",
                !matches!(
                    self.playback_state,
                    PlaybackState::Stopped | PlaybackState::Finished
                ),
            )
            .clicked()
            {
                self.stop_playback();
            }
            if icon_button(
                ui,
                "next.svg",
                include_bytes!("../assets/icons/next.svg"),
                22.0,
                "Morceau suivant",
                next_playlist_index(self.current_index, self.selected_index, self.playlist.len())
                    .is_some(),
            )
            .clicked()
            {
                self.next_track();
            }

            ui.add_space((ui.available_width() - preview_width).max(0.0));
            let (preview_rect, _) =
                ui.allocate_exact_size(egui::vec2(preview_width, 62.0), egui::Sense::hover());
            ui.painter().rect_filled(preview_rect, 6.0, BG_LIST);
            ui.painter()
                .rect_stroke(preview_rect, 6.0, egui::Stroke::new(1.0_f32, BORDER_BRIGHT));
            let cover_rect = egui::Rect::from_min_size(
                preview_rect.min + egui::vec2(8.0, 8.0),
                egui::vec2(46.0, 46.0),
            );
            let _ = ui.put(
                cover_rect,
                svg_image(
                    "defaultcover.svg",
                    include_bytes!("../assets/icons/defaultcover.svg"),
                    46.0,
                    TEXT_MUTED,
                ),
            );
            let painter = ui.painter();
            painter.text(
                preview_rect.left_top() + egui::vec2(62.0, 13.0),
                egui::Align2::LEFT_CENTER,
                "Prochain :",
                egui::FontId::proportional(10.0),
                ACCENT,
            );
            painter.text(
                preview_rect.left_top() + egui::vec2(62.0, 32.0),
                egui::Align2::LEFT_CENTER,
                self.next_title(),
                egui::FontId::proportional(13.0),
                TEXT,
            );
            painter.text(
                preview_rect.left_top() + egui::vec2(62.0, 49.0),
                egui::Align2::LEFT_CENTER,
                "—",
                egui::FontId::proportional(10.0),
                TEXT_SECONDARY,
            );
        });
        ui.add_space(4.0);
    }

    fn draw_tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (index, (label, icon_name, icon_bytes)) in TABS.iter().enumerate() {
                let selected = self.selected_tab == index;
                let response = ui.add(
                    egui::Button::image_and_text(
                        svg_image(icon_name, icon_bytes, 16.0, ACCENT),
                        egui::RichText::new(*label).color(if selected {
                            ACCENT
                        } else {
                            TEXT_SECONDARY
                        }),
                    )
                    .fill(if selected { BG_SECONDARY } else { BG })
                    .min_size(egui::vec2(0.0, 28.0)),
                );
                if response.clicked() {
                    self.selected_tab = index;
                }
            }
        });
        ui.separator();
    }

    fn draw_playlist_tab(&mut self, ui: &mut egui::Ui, hovering_files: bool) {
        ui.horizontal(|ui| {
            if icon_text_button(
                ui,
                "ajout.svg",
                include_bytes!("../assets/icons/ajout.svg"),
                "Ajouter",
                16.0,
                true,
            )
            .clicked()
            {
                self.open_file_dialog();
            }
            if icon_text_button(
                ui,
                "dossier.svg",
                include_bytes!("../assets/icons/dossier.svg"),
                "Dossier",
                16.0,
                true,
            )
            .clicked()
            {
                self.open_folder_dialog();
            }
            if icon_text_button(
                ui,
                "retirer.svg",
                include_bytes!("../assets/icons/retirer.svg"),
                "Retirer",
                16.0,
                self.selected_index.is_some(),
            )
            .clicked()
            {
                if let Some(index) = self.selected_index {
                    self.remove_track(index);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_text_button(
                    ui,
                    "corbeille.svg",
                    include_bytes!("../assets/icons/corbeille.svg"),
                    "Vider",
                    16.0,
                    !self.playlist.is_empty(),
                )
                .clicked()
                {
                    self.clear_playlist();
                }
                ui.label(
                    egui::RichText::new(format!("{} morceaux", self.playlist.len()))
                        .size(11.0)
                        .color(TEXT_MUTED),
                );
            });
        });
        ui.horizontal(|ui| {
            for (mood, icon_name, icon_bytes) in [
                (
                    "Triste",
                    "triste.svg",
                    include_bytes!("../assets/icons/triste.svg").as_slice(),
                ),
                (
                    "Motivation",
                    "motivation.svg",
                    include_bytes!("../assets/icons/motivation.svg").as_slice(),
                ),
                (
                    "Focus",
                    "focus.svg",
                    include_bytes!("../assets/icons/focus.svg").as_slice(),
                ),
                (
                    "Chill",
                    "chill.svg",
                    include_bytes!("../assets/icons/chill.svg").as_slice(),
                ),
                (
                    "Soirée",
                    "soiree.svg",
                    include_bytes!("../assets/icons/soiree.svg").as_slice(),
                ),
                (
                    "Flow",
                    "flow.svg",
                    include_bytes!("../assets/icons/flow.svg").as_slice(),
                ),
            ] {
                let _ = icon_text_button(ui, icon_name, icon_bytes, mood, 16.0, false);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let _ = icon_text_button(
                    ui,
                    "heart.svg",
                    include_bytes!("../assets/icons/heart.svg"),
                    "Coups de coeur",
                    16.0,
                    false,
                );
                let _ = icon_text_button(
                    ui,
                    "mesplaylists.svg",
                    include_bytes!("../assets/icons/mesplaylists.svg"),
                    "Mes Playlists",
                    16.0,
                    false,
                );
            });
        });

        if let Some(message) = self.error_message.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(egui::Color32::from_rgb(255, 115, 115), message);
                if ui.small_button("×").clicked() {
                    self.error_message = None;
                }
            });
        }

        if self.playlist.is_empty() {
            ui.add_space(32.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(if hovering_files {
                        "Relâchez pour ajouter les pistes à la file"
                    } else {
                        "Votre file de lecture est vide"
                    })
                    .size(19.0)
                    .color(TEXT),
                );
                ui.label(
                    egui::RichText::new("Ajoutez des fichiers audio ou déposez-les ici.")
                        .color(TEXT_SECONDARY),
                );
            });
            return;
        }

        let query = self.search_text.to_lowercase();
        let rows: Vec<(usize, String)> = self
            .playlist
            .iter()
            .enumerate()
            .filter_map(|(index, path)| {
                let title = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                title
                    .to_lowercase()
                    .contains(&query)
                    .then_some((index, title))
            })
            .collect();
        let mut play_request = None;
        let mut remove_request = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, title) in rows {
                    ui.horizontal(|ui| {
                        let active = self.current_index == Some(index)
                            && matches!(
                                self.playback_state,
                                PlaybackState::Playing | PlaybackState::Paused
                            );
                        ui.label(egui::RichText::new(if active { "▶" } else { " " }).color(ACCENT));
                        let response = ui.selectable_label(
                            self.selected_index == Some(index),
                            format!("{:02}   {title}", index + 1),
                        );
                        if response.clicked() {
                            self.selected_index = Some(index);
                        }
                        if response.double_clicked() {
                            play_request = Some(index);
                        }
                        if ui
                            .small_button("×")
                            .on_hover_text("Retirer de la file")
                            .clicked()
                        {
                            remove_request = Some(index);
                        }
                    });
                    ui.separator();
                }
            });
        if let Some(index) = remove_request {
            self.remove_track(index);
        } else if let Some(index) = play_request {
            self.play_index(index);
        }
    }

    fn draw_video_tab(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(26.0);
            ui.group(|ui| {
                ui.set_min_size(egui::vec2(ui.available_width(), 220.0));
                ui.vertical_centered(|ui| {
                    ui.add_space(55.0);
                    ui.add(svg_image(
                        "video.svg",
                        include_bytes!("../assets/icons/video.svg"),
                        40.0,
                        TEXT_MUTED,
                    ));
                    ui.label(
                        egui::RichText::new("Lecteur vidéo")
                            .size(19.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.label("Ajoutez une vidéo depuis l’onglet Playlist.");
                    ui.add_space(40.0);
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_enabled(false, egui::Button::new("◀"));
                ui.add_enabled(false, egui::Button::new("▶ / Ⅱ"));
                ui.add_enabled(false, egui::Button::new("■"));
                ui.add_enabled(false, egui::Button::new("▶|"));
                ui.label("00:00 / 00:00");
                ui.add_enabled(false, egui::Button::new("Vitesse 1.0×"));
            });
        });
    }

    fn draw_playlists_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() * 0.32);
                ui.heading("Mes Playlists");
                ui.separator();
                let _ = icon_text_button(
                    ui,
                    "ajout.svg",
                    include_bytes!("../assets/icons/ajout.svg"),
                    "Nouvelle playlist",
                    16.0,
                    false,
                );
                let _ = icon_text_button(
                    ui,
                    "dossier.svg",
                    include_bytes!("../assets/icons/dossier.svg"),
                    "Nouveau dossier",
                    16.0,
                    false,
                );
                ui.horizontal(|ui| {
                    let _ = icon_button(
                        ui,
                        "detail.svg",
                        include_bytes!("../assets/icons/detail.svg"),
                        16.0,
                        "Détails",
                        false,
                    );
                    let _ = icon_button(
                        ui,
                        "arbre.svg",
                        include_bytes!("../assets/icons/arbre.svg"),
                        16.0,
                        "Arborescence",
                        false,
                    );
                    let _ = icon_button(
                        ui,
                        "racine.svg",
                        include_bytes!("../assets/icons/racine.svg"),
                        16.0,
                        "Racine",
                        false,
                    );
                    let _ = icon_button(
                        ui,
                        "editer.svg",
                        include_bytes!("../assets/icons/editer.svg"),
                        16.0,
                        "Modifier",
                        false,
                    );
                });
                ui.label("Aucune playlist enregistrée");
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.heading("Sélectionnez une playlist");
                ui.label(
                    egui::RichText::new("Les playlists personnalisées apparaîtront ici.")
                        .color(TEXT_SECONDARY),
                );
            });
        });
    }

    fn draw_spatial_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("MIXAGE DES CANAUX 5.1");
        ui.group(|ui| {
            ui.label(egui::RichText::new("— AVANT —").small().color(TEXT_MUTED));
            for (name, color) in [
                ("FL", ACCENT),
                ("C", TEXT),
                ("FR", ACCENT),
                ("SL", egui::Color32::from_rgb(126, 207, 207)),
                ("SR", egui::Color32::from_rgb(126, 207, 207)),
                ("LFE", egui::Color32::from_rgb(255, 107, 53)),
            ] {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(name).color(color).strong());
                    let mut gain = 1.0_f32;
                    ui.add_enabled(
                        false,
                        egui::Slider::new(&mut gain, 0.0..=2.0).show_value(false),
                    );
                    ui.label(egui::RichText::new(format!("{gain:.1}")).color(TEXT_SECONDARY));
                });
            }
            ui.label(
                egui::RichText::new("0.0 = muet  ·  1.0 = normal  ·  2.0 = amplifié")
                    .small()
                    .color(TEXT_MUTED),
            );
        });
        ui.add_enabled(
            false,
            egui::Checkbox::new(
                &mut false,
                "Copier le stéréo avant vers les enceintes surround",
            ),
        );
        ui.label("Répartition selon la phase : Avant / arrière");
        ui.label("Mixage mono vers caisson de basse (LFE)");
    }

    fn draw_equalizer_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_enabled(false, egui::Button::new("EQ actif"));
            ui.label("Preset");
            ui.add_enabled(false, egui::Button::new("Plat ▾"));
            ui.add_enabled(false, egui::Button::new("Enregistrer"));
            ui.add_enabled(false, egui::Button::new("Supprimer"));
        });
        ui.add_space(8.0);
        ui.group(|ui| {
            let frequencies = ["20", "80", "200", "500", "1.25k", "3k", "7.5k", "16k"];
            ui.horizontal(|ui| {
                for frequency in frequencies {
                    ui.vertical(|ui| {
                        let mut gain = 0.0_f32;
                        ui.add_enabled(
                            false,
                            egui::Slider::new(&mut gain, -12.0..=12.0)
                                .vertical()
                                .show_value(false),
                        );
                        ui.label(egui::RichText::new(frequency).size(9.0).color(TEXT_MUTED));
                    });
                }
            });
        });
        ui.label(
            egui::RichText::new("Curseurs par bandes  ·  Courbe libre")
                .small()
                .color(TEXT_SECONDARY),
        );
    }

    fn draw_rotation_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled(
            false,
            egui::Checkbox::new(&mut false, "Activer la rotation orbitale"),
        );
        ui.horizontal(|ui| {
            ui.group(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(220.0, 220.0), egui::Sense::hover());
                let center = rect.center();
                let painter = ui.painter();
                painter.circle_stroke(center, 75.0, egui::Stroke::new(1.0_f32, BORDER_BRIGHT));
                for index in 0..4 {
                    let angle = std::f32::consts::FRAC_PI_2 * index as f32;
                    let point = center + egui::vec2(angle.cos(), angle.sin()) * 75.0;
                    painter.circle_filled(point, 8.0, ACCENT);
                }
                painter.circle_filled(center + egui::vec2(-38.0, 0.0), 7.0, ACCENT);
                painter.circle_filled(
                    center + egui::vec2(38.0, 0.0),
                    7.0,
                    egui::Color32::from_rgb(80, 160, 220),
                );
            });
            ui.vertical(|ui| {
                ui.group(|ui| {
                    ui.label("VITESSE DE ROTATION");
                    let mut speed = 0.2_f32;
                    ui.add_enabled(false, egui::Slider::new(&mut speed, 0.01..=2.0));
                    ui.horizontal(|ui| {
                        ui.add_enabled(false, egui::Button::new("Lent"));
                        ui.add_enabled(false, egui::Button::new("Moyen"));
                        ui.add_enabled(false, egui::Button::new("Rapide"));
                    });
                });
                ui.group(|ui| {
                    ui.label("ÉTALEMENT ANGULAIRE");
                    let mut spread = 0.5_f32;
                    ui.add_enabled(false, egui::Slider::new(&mut spread, 0.0..=1.0));
                    ui.label("0 % = 1 enceinte   /   100 % = 3 enceintes");
                });
                ui.group(|ui| {
                    ui.label("ANGLE ENTRE L ET R");
                    let mut angle = 1.0_f32;
                    ui.add_enabled(false, egui::Slider::new(&mut angle, 0.0..=1.0));
                });
            });
        });
        ui.label("La source gauche (orange) tourne autour des enceintes ; la source droite reste à l’opposé.");
    }

    fn draw_vinyl_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_enabled(
                false,
                egui::Checkbox::new(&mut false, "Activer l'effet vinyle"),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled(false, egui::Button::new("Neuf"));
                ui.add_enabled(false, egui::Button::new("Usé"));
                ui.add_enabled(false, egui::Button::new("Très usé"));
            });
        });
        ui.group(|ui| {
            ui.set_min_height(150.0);
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(egui::RichText::new("◉").size(42.0).color(ACCENT));
                ui.label(
                    egui::RichText::new("Moteur  ·  Wow & Flutter  ·  Crépitements")
                        .color(TEXT_SECONDARY),
                );
            });
        });
        for setting in [
            "Vitesse",
            "Aléatoire",
            "Wow (amplitude)",
            "Flutter (amplitude)",
            "Bruit de fond (hiss)",
        ] {
            ui.horizontal(|ui| {
                ui.label(setting);
                let mut value = 0.25_f32;
                ui.add_enabled(
                    false,
                    egui::Slider::new(&mut value, 0.0..=1.0).show_value(false),
                );
            });
        }
    }

    fn draw_settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tab, filename, bytes) in [
                (
                    "Audio",
                    "surround.svg",
                    include_bytes!("../assets/icons/surround.svg").as_slice(),
                ),
                (
                    "Raccourcis",
                    "raccourcis.svg",
                    include_bytes!("../assets/icons/raccourcis.svg").as_slice(),
                ),
                (
                    "Démarrage",
                    "demarrage.svg",
                    include_bytes!("../assets/icons/demarrage.svg").as_slice(),
                ),
                (
                    "Couleurs",
                    "palette.svg",
                    include_bytes!("../assets/icons/palette.svg").as_slice(),
                ),
                (
                    "Polices",
                    "police.svg",
                    include_bytes!("../assets/icons/police.svg").as_slice(),
                ),
                (
                    "Bibliothèque",
                    "arbre.svg",
                    include_bytes!("../assets/icons/arbre.svg").as_slice(),
                ),
                (
                    "Langue",
                    "langue.svg",
                    include_bytes!("../assets/icons/langue.svg").as_slice(),
                ),
            ] {
                let _ = icon_text_button(ui, filename, bytes, tab, 16.0, false);
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Paramètres audio");
            ui.group(|ui| {
                ui.label("Périphérique de sortie");
                ui.add_enabled(
                    false,
                    egui::Button::new("Périphérique de sortie par défaut"),
                );
                ui.add_enabled(
                    false,
                    egui::Checkbox::new(&mut false, "Normalisation du volume"),
                );
                ui.label("Égaliseur, sortie 5.1 et traitement spatial");
                let _ = icon_text_button(
                    ui,
                    "oneboucle.svg",
                    include_bytes!("../assets/icons/oneboucle.svg"),
                    "Boucle sur un morceau",
                    16.0,
                    false,
                );
            });
            ui.heading("Interface");
            ui.group(|ui| {
                ui.label("Thème");
                ui.horizontal(|ui| {
                    let _ = icon_text_button(
                        ui,
                        "palette.svg",
                        include_bytes!("../assets/icons/palette.svg"),
                        "Couleurs",
                        16.0,
                        false,
                    );
                    for theme in [
                        "Défaut",
                        "Bleu nuit",
                        "Vert terminal",
                        "Violet",
                        "Interface claire",
                    ] {
                        ui.add_enabled(false, egui::Button::new(theme));
                    }
                });
                ui.label("Police : Segoe UI   ·   Taille : 13");
            });
            ui.heading("Bibliothèque");
            ui.group(|ui| {
                ui.label("Dossiers musicaux");
                let _ = icon_text_button(
                    ui,
                    "dossier.svg",
                    include_bytes!("../assets/icons/dossier.svg"),
                    "Ajouter un dossier",
                    16.0,
                    false,
                );
                let _ = icon_text_button(
                    ui,
                    "sauvegarde.svg",
                    include_bytes!("../assets/icons/sauvegarde.svg"),
                    "Sauvegarder",
                    16.0,
                    false,
                );
                ui.label("Langue : Français");
            });
        });
    }

    fn draw_active_tab(&mut self, ui: &mut egui::Ui, hovering_files: bool) {
        match self.selected_tab {
            0 => self.draw_playlist_tab(ui, hovering_files),
            1 => self.draw_video_tab(ui),
            2 => self.draw_playlists_tab(ui),
            3 => self.draw_spatial_tab(ui),
            4 => self.draw_equalizer_tab(ui),
            5 => self.draw_rotation_tab(ui),
            6 => self.draw_vinyl_tab(ui),
            _ => self.draw_settings_tab(ui),
        }
    }
}

fn svg_image(
    filename: &'static str,
    bytes: &'static [u8],
    size: f32,
    tint: egui::Color32,
) -> egui::Image<'static> {
    egui::Image::from_bytes(format!("bytes://{filename}"), bytes)
        .fit_to_exact_size(egui::vec2(size, size))
        .tint(tint)
}

fn icon_button(
    ui: &mut egui::Ui,
    filename: &'static str,
    bytes: &'static [u8],
    icon_size: f32,
    tooltip: &str,
    enabled: bool,
) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::image(svg_image(filename, bytes, icon_size, ACCENT))
            .min_size(egui::vec2(icon_size + 12.0, icon_size + 12.0)),
    );
    response.on_hover_text(tooltip)
}

fn icon_text_button(
    ui: &mut egui::Ui,
    filename: &'static str,
    bytes: &'static [u8],
    label: &str,
    icon_size: f32,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::image_and_text(
            svg_image(filename, bytes, icon_size, ACCENT),
            egui::RichText::new(label).color(TEXT),
        )
        .min_size(egui::vec2(0.0, 27.0)),
    )
}

impl eframe::App for SolarSoundApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive_player_events();
        let dropped_files = context.input(|input| input.raw.dropped_files.clone());
        for file in dropped_files {
            if let Some(path) = file.path {
                if is_audio_file(&path) {
                    self.add_files([path]);
                } else {
                    self.error_message = Some("format audio non pris en charge".to_owned());
                }
            } else {
                self.error_message =
                    Some("le chemin du fichier déposé est inaccessible".to_owned());
            }
        }
        let hovering_files = context.input(|input| !input.raw.hovered_files.is_empty());

        egui::CentralPanel::default().show(context, |ui| {
            ui.add_space(2.0);
            self.draw_menu_bar(ui);
            self.draw_header(ui);
            ui.separator();
            self.draw_track_area(ui);
            ui.add_space(4.0);
            self.draw_progress(ui);
            self.draw_transport(ui);
            self.draw_tabs(ui);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.draw_active_tab(ui, hovering_files));
            ui.separator();
            ui.label(
                egui::RichText::new(playback_state_label(self.playback_state))
                    .size(10.0)
                    .color(TEXT_MUTED),
            );
        });
        context.request_repaint_after(Duration::from_millis(100));
    }
}

fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| AUDIO_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn collect_audio_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            files.extend(collect_audio_files(&path)?);
        } else if is_audio_file(&path) {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn playback_state_label(state: PlaybackState) -> &'static str {
    match state {
        PlaybackState::Stopped => "Arrêté",
        PlaybackState::Loading => "Chargement",
        PlaybackState::Playing => "Lecture",
        PlaybackState::Paused => "En pause",
        PlaybackState::Finished => "Terminé",
    }
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 3_600 {
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3_600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn previous_playlist_index(current: Option<usize>, selected: Option<usize>) -> Option<usize> {
    current.or(selected)?.checked_sub(1)
}

fn next_playlist_index(
    current: Option<usize>,
    selected: Option<usize>,
    playlist_len: usize,
) -> Option<usize> {
    current
        .or(selected)
        .map_or(Some(0), |index| index.checked_add(1))
        .filter(|index| *index < playlist_len)
}

#[cfg(test)]
mod tests {
    use super::{format_duration, next_playlist_index, previous_playlist_index};
    use crate::ui::playback_state_label;
    use solarsound::player::PlaybackState;
    use std::time::Duration;

    #[test]
    fn playlist_navigation_starts_at_first_track_and_does_not_wrap() {
        assert_eq!(next_playlist_index(None, None, 2), Some(0));
        assert_eq!(next_playlist_index(None, Some(0), 2), Some(1));
        assert_eq!(next_playlist_index(Some(1), None, 2), None);
        assert_eq!(previous_playlist_index(Some(0), None), None);
        assert_eq!(previous_playlist_index(None, Some(1)), Some(0));
    }

    #[test]
    fn elapsed_time_formats_minutes_and_hours() {
        assert_eq!(format_duration(Duration::from_secs(125)), "02:05");
        assert_eq!(format_duration(Duration::from_secs(3_661)), "01:01:01");
    }

    #[test]
    fn playback_labels_are_localized() {
        assert_eq!(playback_state_label(PlaybackState::Playing), "Lecture");
        assert_eq!(playback_state_label(PlaybackState::Paused), "En pause");
    }
}

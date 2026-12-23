//! Onglet « Paroles ». La recherche est dans `solarsound::lyrics` ; ici on la
//! lance dans un thread et on affiche le résultat en suivant la lecture.

use std::f64::consts::PI;
use std::f32::consts::PI as PI_F32;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Align, Color32, Layout, RichText, Rounding, Ui, Vec2};
use solarsound::cd;
use solarsound::lyrics::{find_lyrics, line_at, LyricLine, Lyrics, LyricsQuery};
use solarsound::paths;
use solarsound::player::{PlaybackState, PlayerController};

use super::{accent, accent_dark, bg, bg_secondary, text_muted, text_primary, SolarSoundApp};

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Loading(Receiver<Result<Option<Lyrics>, String>>),
    Done(Option<Lyrics>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct LyricsUi {
    /// Morceau auquel correspond `status`.
    key: Option<(PathBuf, LyricsQuery)>,
    status: Status,
    /// Dernière ligne centrée : on ne fait défiler que lorsqu'elle change.
    shown_line: Option<usize>,
    /// Correction manuelle en secondes (positif = paroles plus tôt).
    offset: f32,
    /// Mode plein écran activé.
    fullscreen: bool,
    /// Phase d'animation pour les effets de fond.
    animation_phase: f32,
    /// Dernière ligne survolée.
    hovered_line: Option<usize>,
}

impl SolarSoundApp {
    /// Morceau en cours de lecture (ou sélectionné) et ses informations.
    fn lyrics_target(&self) -> Option<(PathBuf, LyricsQuery)> {
        let index = self.current_index.or(self.selected_index)?;
        let path = self.playlist.get(index)?;
        // Tant que les tags ne sont pas lus, on attend.
        let metadata = self.track_metadata.get(path)?.as_ref().ok()?;
        let query = LyricsQuery {
            title: metadata.display.title.clone(),
            artist: metadata.display.artist.clone(),
            album: metadata.display.album.clone(),
            duration: metadata.display.duration,
        };
        Some((path.clone(), query))
    }

    fn start_lyrics_search(&mut self, path: PathBuf, query: LyricsQuery) {
        let (sender, receiver) = mpsc::channel();
        self.lyrics.key = Some((path.clone(), query.clone()));
        self.lyrics.shown_line = None;
        self.lyrics.offset = 0.0;
        // Le réseau peut prendre plusieurs secondes : jamais dans le thread UI.
        let worker = thread::Builder::new()
            .name("solarsound-lyrics".to_owned())
            .spawn(move || {
                let track = (!cd::is_cd_path(&path)).then_some(path.as_path());
                let cache = paths::user_data_dir().ok().map(|dir| dir.join("lyrics"));
                let result = find_lyrics(track, cache.as_deref(), &query)
                    .map_err(|error| error.to_string());
                // Échec d'envoi = l'utilisateur a changé de morceau entre-temps.
                let _ = sender.send(result);
            });
        self.lyrics.status = match worker {
            Ok(_) => Status::Loading(receiver),
            Err(error) => Status::Failed(error.to_string()),
        };
    }

    /// Récupère la réponse du thread, sans bloquer.
    fn poll_lyrics(&mut self) {
        if let Status::Loading(receiver) = &self.lyrics.status {
            self.lyrics.status = match receiver.try_recv() {
                Ok(Ok(lyrics)) => Status::Done(lyrics),
                Ok(Err(error)) => Status::Failed(error),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    Status::Failed("recherche interrompue".to_owned())
                }
            };
        }
    }

    pub(super) fn draw_lyrics_tab(&mut self, ui: &mut Ui) {
        // Réinitialiser le survol au début de chaque frame
        self.lyrics.hovered_line = None;
        
        // Gestion de la touche Échap pour sortir du plein écran
        if self.lyrics.fullscreen {
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                self.lyrics.fullscreen = false;
            }
        }

        // Toujours poller les événements de recherche
        self.poll_lyrics();

        // Si on est en plein écran, afficher la fenêtre plein écran
        if self.lyrics.fullscreen {
            draw_fullscreen_lyrics_window(self, ui);
            return;
        }

        // Barre de contrôle avec bouton plein écran
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Plein écran").clicked() {
                    self.lyrics.fullscreen = true;
                }
            });
        });
        ui.separator();

        // Vérifier si on peut lancer la recherche
        let Some((path, query)) = self.lyrics_target() else {
            message(ui, "Lance un morceau pour voir ses paroles.");
            return;
        };
        
        // La recherche ne part que si l'onglet est ouvert.
        if self.lyrics.key.as_ref() != Some(&(path.clone(), query.clone())) {
            self.start_lyrics_search(path, query);
        }

        // La position n'a de sens que si ce morceau est chargé dans le lecteur.
        let playing = self.current_index.is_some()
            && self.playback_state != PlaybackState::Stopped;
        let position = self.position;
        let mut retry = false;

        match &self.lyrics.status {
            Status::Idle | Status::Loading(_) => message(ui, "Recherche des paroles…"),
            Status::Failed(error) => {
                message(ui, &format!("Recherche impossible : {error}"));
                retry = ui.button("Réessayer").clicked();
            }
            Status::Done(None) => {
                message(ui, "Aucune parole trouvée pour ce morceau.");
                retry = ui.button("Réessayer").clicked();
            }
            Status::Done(Some(Lyrics::Instrumental)) => message(ui, "Morceau instrumental."),
            Status::Done(Some(Lyrics::Plain(text))) => {
                message(ui, "Paroles non synchronisées");
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| ui.label(RichText::new(text).size(16.0)));
                    });
            }
            Status::Done(Some(Lyrics::Synced(lines))) => {
                offset_controls(ui, &mut self.lyrics.offset);
                let shifted = shift(position, self.lyrics.offset);
                let current = playing.then(|| line_at(lines, shifted)).flatten();
                let changed = current != self.lyrics.shown_line;
                self.lyrics.shown_line = current;
                let lines_clone = lines.to_vec();
                synced_view(ui, &lines_clone, current, changed, self);
            }
        }
        if retry {
            self.lyrics.key = None;
        }
    }
}

fn shift(position: Duration, offset: f32) -> Duration {
    let delta = Duration::from_secs_f32(offset.abs());
    if offset >= 0.0 {
        position + delta
    } else {
        position.saturating_sub(delta)
    }
}

fn message(ui: &mut Ui, text: &str) {
    ui.vertical_centered(|ui| ui.label(RichText::new(text).color(text_muted())));
}

fn offset_controls(ui: &mut Ui, offset: &mut f32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Décalage").color(text_muted()));
        if ui.button("−0,5 s").clicked() {
            *offset -= 0.5;
        }
        if ui.button("+0,5 s").clicked() {
            *offset += 0.5;
        }
        ui.label(RichText::new(format!("{offset:+.1} s")).color(text_muted()));
    });
}

fn synced_view(ui: &mut Ui, lines: &[LyricLine], current: Option<usize>, scroll: bool, app: &mut SolarSoundApp) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Marge haute et basse : la première et la dernière ligne
            // peuvent ainsi arriver au centre.
            let margin = ui.clip_rect().height() / 2.0;
            ui.add_space(margin);
            ui.vertical_centered(|ui| {
                for (index, line) in lines.iter().enumerate() {
                    let text = if line.text.is_empty() {
                        "♪"
                    } else {
                        &line.text
                    };
                    let is_current = current == Some(index);
                    let is_hovered = app.lyrics.hovered_line == Some(index);
                    
                    // Déterminer le style en fonction de l'état
                    let rich = if is_current {
                        RichText::new(text).size(22.0).color(accent()).strong()
                    } else if is_hovered {
                        RichText::new(text).size(18.0).color(accent_dark()).strong()
                    } else {
                        RichText::new(text).size(16.0).color(text_primary())
                    };
                    
                    // Rendre la ligne cliquable et détecter le survol
                    let response = ui.link(rich);
                    
                    // Mettre à jour l'état de survol
                    if response.hovered() {
                        app.lyrics.hovered_line = Some(index);
                    }
                    
                    // Détection du clic pour la navigation
                    if response.clicked() {
                        if let Err(error) = app.player.seek(line.start) {
                            app.error_message = Some(format!("impossible de déplacer la lecture : {error}"));
                        }
                    }
                    
                    if scroll && is_current {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            });
            ui.add_space(margin);
        });
}

/// Dessine l'interface plein écran avec animations et style personnalisé
fn draw_fullscreen_lyrics_window(app: &mut SolarSoundApp, ui: &mut Ui) {
    // Réinitialiser le survol au début de chaque frame
    app.lyrics.hovered_line = None;
    
    // Créer une fenêtre plein écran modale
    let mut open = true;
    egui::Window::new("Paroles - Plein écran")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .title_bar(false)
        .fixed_size(ui.ctx().screen_rect().size())
        .fixed_pos(egui::Pos2::new(0.0, 0.0))
        .show(ui.ctx(), |ui| {
            // Mettre à jour l'animation avec le temps écoulé
            let time = ui.ctx().input(|i| i.time);
            app.lyrics.animation_phase = (time as f32) * 0.5;
            
            // Obtenir la taille de l'écran
            let screen_size = ui.available_size();
            
            // Dessiner l'arrière-plan animé
            draw_animated_background(ui, screen_size);
            
            // Contenu central avec les paroles
            ui.centered_and_justified(|ui| {
                // Espace vertical pour centrer
                ui.add_space(30.0);
                
                // Déterminer la couleur du texte - FORCE BLANC pour fond noir/orange
                let text_color = Color32::WHITE;
                
                // Titre
                ui.label(RichText::new("Paroles").color(text_color).size(28.0).strong());
                ui.add_space(30.0);
                
                // ===== DEBUG : afficher l'état actuel =====
                let status_debug = match &app.lyrics.status {
                    Status::Idle => "Idle",
                    Status::Loading(_) => "Loading",
                    Status::Failed(e) => &format!("Failed: {}", e),
                    Status::Done(None) => "Done(None)",
                    Status::Done(Some(Lyrics::Instrumental)) => "Instrumental",
                    Status::Done(Some(Lyrics::Plain(_))) => "Plain text",
                    Status::Done(Some(Lyrics::Synced(lines))) => &format!("Synced: {} lines", lines.len()),
                };
                ui.label(RichText::new(format!("ÉTAT: {}", status_debug)).color(text_color).size(20.0).strong());
                
                // Debug : track name
                let track_name = if let Some(index) = app.current_index.or(app.selected_index) {
                    if let Some(path) = app.playlist.get(index) {
                        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "unknown".to_string())
                    } else {
                        "invalid index".to_string()
                    }
                } else {
                    "no track".to_string()
                };
                ui.label(RichText::new(format!("Morceau: {}", track_name)).color(text_color).size(16.0));
                
                // Debug : metadata key
                let metadata_title = app.lyrics.key.as_ref().map(|(_, q)| q.title.clone()).unwrap_or_else(|| "None".to_string());
                ui.label(RichText::new(format!("Metadata: {}", metadata_title)).color(text_color).size(16.0));
                
                ui.add_space(20.0);
                
                // ===== AFFICHAGE DES PAROLES =====
                let playing = app.current_index.is_some() && app.playback_state != PlaybackState::Stopped;
                let position = app.position;
                let shifted = shift(position, app.lyrics.offset);
                let available_width = screen_size.x * 0.8;
                let text_bg_color = create_text_bg_color();
                
                match &app.lyrics.status {
                    Status::Idle | Status::Loading(_) => {
                        ui.label(RichText::new("Chargement des paroles...").color(text_color).size(24.0));
                    }
                    Status::Failed(error) => {
                        ui.label(RichText::new(format!("Erreur: {}", error)).color(text_color).size(20.0));
                    }
                    Status::Done(None) => {
                        ui.label(RichText::new("Aucune parole trouvée pour ce morceau.").color(text_color).size(20.0));
                    }
                    Status::Done(Some(Lyrics::Instrumental)) => {
                        ui.label(RichText::new("Morceau instrumental.").color(text_color).size(20.0));
                    }
                    Status::Done(Some(Lyrics::Plain(text))) => {
                        // Paroles non synchronisées - afficher dans un cadre
                        egui::Frame::group(ui.style())
                            .fill(text_bg_color)
                            .rounding(Rounding::same(20.0))
                            .inner_margin(egui::Margin::symmetric(40.0, 30.0))
                            .show(ui, |ui| {
                                ui.set_width(available_width);
                                ui.vertical_centered(|ui| {
                                    ui.label(RichText::new(text).size(30.0).color(text_color));
                                });
                            });
                    }
                    Status::Done(Some(Lyrics::Synced(lines))) => {
                        if lines.is_empty() {
                            ui.label(RichText::new("Paroles vides.").color(text_color).size(20.0));
                        } else {
                            render_synced_lyrics_fullscreen(
                                ui, lines, playing, shifted, available_width, text_color, text_bg_color,
                                &mut app.lyrics.shown_line, &mut app.lyrics.hovered_line, &app.player, &mut app.error_message
                            );
                        }
                    }
                }
                
                // Bouton pour quitter le plein écran - style discret
                ui.add_space(50.0);
                if ui.link(RichText::new("Quitter (Échap)").size(18.0).color(text_color.linear_multiply(0.7))).clicked() {
                    app.lyrics.fullscreen = false;
                }
            });
        });
    
    // Si la fenêtre est fermée, quitter le mode plein écran
    if !open {
        app.lyrics.fullscreen = false;
    }
}

/// Retourne une couleur qui contraste avec le fond actuel
fn get_contrast_color() -> Color32 {
    if accent().r() > 150 && accent().g() > 150 && accent().b() > 150 {
        Color32::from_rgb(0, 0, 0)
    } else {
        Color32::from_rgb(255, 255, 255)
    }
}

/// Affiche le contenu des paroles selon leur état
fn render_lyrics_content(app: &mut SolarSoundApp, ui: &mut Ui, screen_size: Vec2, text_color: Color32) {
    let playing = app.current_index.is_some() && app.playback_state != PlaybackState::Stopped;
    let position = app.position;
    let shifted = shift(position, app.lyrics.offset);
    let text_bg_color = create_text_bg_color();
    let available_width = screen_size.x * 0.8;
    
    // Extraire les données sans emprunt mutable
    let status = &app.lyrics.status;
    
    // Debug : afficher l'état actuel pour diagnostic
    let status_debug = match status {
        Status::Idle => "Idle",
        Status::Loading(_) => "Loading",
        Status::Failed(e) => &format!("Failed: {}", e),
        Status::Done(None) => "Done(None)",
        Status::Done(Some(Lyrics::Instrumental)) => "Instrumental",
        Status::Done(Some(Lyrics::Plain(_))) => "Plain text",
        Status::Done(Some(Lyrics::Synced(lines))) => &format!("Synced: {} lines", lines.len()),
    };
    ui.label(RichText::new(format!("ÉTAT: {}", status_debug)).color(text_color).size(20.0).strong());
    
    // Debug supplémentaire : afficher si on a un morceau sélectionné
    let has_track = app.current_index.is_some() || app.selected_index.is_some();
    let track_name = if let Some(index) = app.current_index.or(app.selected_index) {
        if let Some(path) = app.playlist.get(index) {
            path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "unknown".to_string())
        } else {
            "invalid index".to_string()
        }
    } else {
        "no track".to_string()
    };
    ui.label(RichText::new(format!("Morceau: {}", track_name)).color(text_color).size(16.0));
    ui.label(RichText::new(format!("Metadata: {:?}", app.lyrics.key.as_ref().map(|(p, q)| q.title.clone()).unwrap_or_else(|| "None".to_string()))).color(text_color).size(16.0));
    
    match status {
        Status::Idle | Status::Loading(_) => {
            ui.label(RichText::new("Chargement des paroles…").color(text_color).size(24.0));
        }
        Status::Failed(error) => {
            ui.label(RichText::new(format!("Erreur: {}", error)).color(text_color).size(20.0));
        }
        Status::Done(None) => {
            ui.label(RichText::new("Aucune parole trouvée pour ce morceau.").color(text_color).size(20.0));
        }
        Status::Done(Some(Lyrics::Instrumental)) => {
            ui.label(RichText::new("Morceau instrumental.").color(text_color).size(20.0));
        }
        Status::Done(Some(Lyrics::Plain(text))) => {
            render_plain_lyrics(ui, text, available_width, text_color, text_bg_color);
        }
        Status::Done(Some(Lyrics::Synced(lines))) => {
            if lines.is_empty() {
                ui.label(RichText::new("Paroles vides.").color(text_color).size(20.0));
            } else {
                render_synced_lyrics(
                    ui, lines, playing, position, shifted, available_width, text_color, text_bg_color,
                    &mut app.lyrics.shown_line, &mut app.lyrics.hovered_line, &app.player, &mut app.error_message
                );
            }
        }
    }
}

/// Crée un fond semi-transparent pour le texte
fn create_text_bg_color() -> Color32 {
    // Fond semi-transparent noir pour le texte en plein écran
    Color32::from_rgba_premultiplied(0, 0, 0, 180)
}

/// Affiche les paroles synchronisées en plein écran
fn render_synced_lyrics_fullscreen(
    ui: &mut Ui,
    lines: &[LyricLine],
    playing: bool,
    shifted: Duration,
    width: f32,
    text_color: Color32,
    bg_color: Color32,
    shown_line: &mut Option<usize>,
    hovered_line: &mut Option<usize>,
    player: &PlayerController,
    error_message: &mut Option<String>,
) {
    let current = playing.then(|| line_at(lines, shifted)).flatten();
    let changed = current != *shown_line;
    *shown_line = current;

    egui::Frame::group(ui.style())
        .fill(bg_color)
        .rounding(Rounding::same(20.0))
        .inner_margin(egui::Margin::symmetric(40.0, 30.0))
        .show(ui, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        for (index, line) in lines.iter().enumerate() {
                            let text = if line.text.is_empty() {
                                "♪"
                            } else {
                                &line.text
                            };
                            
                            let is_current = current == Some(index);
                            let is_hovered = *hovered_line == Some(index);
                            
                            // Style pour plein écran - GRANDE TAILLE
                            let (size, color, weight) = if is_current {
                                (42.0, accent(), true)
                            } else if is_hovered {
                                (34.0, accent_dark(), true)
                            } else {
                                (28.0, text_color, false)
                            };
                            
                            let rich = if weight {
                                RichText::new(text).size(size).color(color).strong()
                            } else {
                                RichText::new(text).size(size).color(color)
                            };
                            
                            ui.add_space(20.0);
                            
                            // Rendre la ligne cliquable
                            let response = ui.link(rich);
                            
                            // Détection du survol
                            if response.hovered() {
                                *hovered_line = Some(index);
                            }
                            
                            // Détection du clic pour la navigation
                            if response.clicked() {
                                if let Err(error) = player.seek(line.start) {
                                    *error_message = Some(format!("impossible de déplacer la lecture : {error}"));
                                }
                            }
                            
                            if changed && is_current {
                                response.scroll_to_me(Some(Align::Center));
                            }
                            
                            ui.add_space(20.0);
                        }
                    });
                });
        });
}

/// Affiche les paroles non synchronisées
fn render_plain_lyrics(ui: &mut Ui, text: &str, width: f32, text_color: Color32, bg_color: Color32) {
    egui::Frame::group(ui.style())
        .fill(bg_color)
        .rounding(Rounding::same(20.0))
        .inner_margin(egui::Margin::symmetric(40.0, 30.0))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(text).size(30.0).color(text_color));
            });
        });
}

/// Affiche les paroles synchronisées
fn render_synced_lyrics(
    ui: &mut Ui,
    lines: &[LyricLine],
    playing: bool,
    position: Duration,
    shifted: Duration,
    width: f32,
    text_color: Color32,
    bg_color: Color32,
    shown_line: &mut Option<usize>,
    hovered_line: &mut Option<usize>,
    player: &PlayerController,
    error_message: &mut Option<String>,
) {
    let current = playing.then(|| line_at(lines, shifted)).flatten();
    let changed = current != *shown_line;
    *shown_line = current;

    egui::Frame::group(ui.style())
        .fill(bg_color)
        .rounding(Rounding::same(20.0))
        .inner_margin(egui::Margin::symmetric(40.0, 30.0))
        .show(ui, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        for (index, line) in lines.iter().enumerate() {
                            render_lyric_line(ui, line, index, current, changed, text_color, hovered_line, player, error_message);
                        }
                    });
                });
        });
}

/// Affiche une ligne de parole
fn render_lyric_line(
    ui: &mut Ui,
    line: &LyricLine,
    index: usize,
    current: Option<usize>,
    changed: bool,
    base_text_color: Color32,
    hovered_line: &mut Option<usize>,
    player: &PlayerController,
    error_message: &mut Option<String>,
) {
    let text = if line.text.is_empty() {
        "♪"
    } else {
        &line.text
    };
    
    let is_current = current == Some(index);
    let is_hovered = *hovered_line == Some(index);

    // Déterminer le style
    let (size, color, weight) = if is_current {
        (42.0, accent(), true)
    } else if is_hovered {
        (34.0, accent_dark(), true)
    } else {
        (28.0, base_text_color, false)
    };

    let rich = if weight {
        RichText::new(text).size(size).color(color).strong()
    } else {
        RichText::new(text).size(size).color(color)
    };

    // Espacement
    ui.add_space(20.0);

    // Rendre la ligne cliquable
    let response = ui.link(rich);

    // Détection du survol
    if response.hovered() {
        *hovered_line = Some(index);
    }

    // Détection du clic pour la navigation
    if response.clicked() {
        if let Err(error) = player.seek(line.start) {
            *error_message = Some(format!("impossible de déplacer la lecture : {error}"));
        }
    }

    if changed && is_current {
        response.scroll_to_me(Some(Align::Center));
    }

    ui.add_space(20.0);
}

/// Dessine un arrière-plan animé avec des formes liquides et fluides
fn draw_animated_background(ui: &mut Ui, screen_size: Vec2) {
    let painter = ui.painter();
    let time = ui.ctx().input(|i| i.time);
    
    // Couleurs basées sur le thème
    let accent_color = accent();
    let accent_dark_color = accent_dark();
    let bg_secondary_color = bg_secondary();
    
    // Centre de l'écran
    let center = screen_size / 2.0;
    
    // Paramètres pour des animations plus fluides et moins agitées
    // Vitesse divisée par 3 pour plus de calme
    let slow_time = time * 0.3;
    
    // Dessiner 4 « bulles » liquides avec bord flou et déformation
    for i in 0..4 {
        let offset = i as f64 * PI * 0.5; // Répartition en cercle
        
        // Position de base en cercle autour du centre
        let angle = offset + slow_time * 0.1;
        let distance_from_center = 200.0 + (slow_time * 0.05).sin() * 50.0;
        let base_x = center.x as f64 + angle.cos() * distance_from_center;
        let base_y = center.y as f64 + angle.sin() * distance_from_center;
        
        // Déformation « liquide » : perturbation sinusoïdale
        let deformation_x = (slow_time * 0.2 + offset).sin() * 40.0;
        let deformation_y = (slow_time * 0.15 + offset * 1.3).cos() * 30.0;
        let x = base_x + deformation_x;
        let y = base_y + deformation_y;
        
        // Taille variable (pulsation lente)
        let base_radius = 80.0 + i as f64 * 15.0;
        let pulse = (slow_time * 0.5 + offset * 0.5).sin() * 0.3 + 0.7; // 0.4 à 1.0
        let radius = base_radius * pulse as f64;
        
        let pos = egui::Pos2::new(x as f32, y as f32);
        
        // Opacité variable lente
        let alpha_base = 60 + i * 10; // 60 à 90
        let alpha_variation = ((slow_time * 0.3 + offset * 0.8).sin() * 20.0).abs() as u8;
        let alpha = (alpha_base + alpha_variation).min(120) as u8;
        
        // Créer la couleur de la bulle
        let hue_factor = i as f64 * 0.25; // Variation subtile de teinte
        let color = interpolate_color(&accent_dark_color, &accent_color, 0.3 + hue_factor as f32 * 0.15);
        
        // Dessiner la bulle principale
        let circle_color = Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), alpha);
        painter.circle_filled(pos, radius as f32, circle_color);
        
        // Ajouter un bord flou en dessinant des cercles concentriques avec opacité décroissante
        for blur_ring in 1..=3 {
            let blur_radius = radius + blur_ring as f64 * 8.0;
            let blur_alpha = (alpha as f32 * (1.0 - blur_ring as f32 * 0.35)) as u8;
            if blur_alpha > 5 {
                let blur_color = Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), blur_alpha);
                painter.circle_filled(pos, blur_radius as f32, blur_color);
            }
        }
        
        // Ajouter des déformations supplémentaires pour l'effet liquide
        // (petits cercles autour de la bulle principale)
        for j in 0..2 {
            let sub_offset = j as f64 * PI;
            let sub_angle = sub_offset + slow_time * 0.4 + offset * 0.5;
            let sub_distance = radius * 0.6;
            let sub_x = x + sub_angle.cos() * sub_distance;
            let sub_y = y + sub_angle.sin() * sub_distance;
            let sub_radius = radius * 0.2 * (0.7 + (slow_time * 0.8 + sub_offset).sin() * 0.3).abs();
            let sub_alpha = (alpha as f32 * 0.6) as u8;
            
            let sub_pos = egui::Pos2::new(sub_x as f32, sub_y as f32);
            let sub_color = Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), sub_alpha);
            painter.circle_filled(sub_pos, sub_radius as f32, sub_color);
        }
    }
    
    // Ajouter un léger voilage de fond pour adoucir
    let veil_alpha = 15;
    let veil_color = Color32::from_rgba_premultiplied(
        accent_color.r(), accent_color.g(), accent_color.b(), veil_alpha
    );
    painter.rect_filled(
        egui::Rect::from_min_size(egui::Pos2::new(0.0, 0.0), screen_size),
        Rounding::same(0.0),
        veil_color
    );
}

/// Interpole entre deux couleurs
fn interpolate_color(c1: &Color32, c2: &Color32, factor: f32) -> Color32 {
    let factor = factor.clamp(0.0, 1.0);
    let r = (c1.r() as f32 * (1.0 - factor) + c2.r() as f32 * factor) as u8;
    let g = (c1.g() as f32 * (1.0 - factor) + c2.g() as f32 * factor) as u8;
    let b = (c1.b() as f32 * (1.0 - factor) + c2.b() as f32 * factor) as u8;
    Color32::from_rgb(r, g, b)
}


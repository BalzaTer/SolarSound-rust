//! Onglet « Paroles ». La recherche est dans `solarsound::lyrics` ; ici on la
//! lance dans un thread et on affiche le résultat en suivant la lecture.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, RichText, Ui};
use solarsound::cd;
use solarsound::lyrics::{find_lyrics, line_at, LyricLine, Lyrics, LyricsQuery};
use solarsound::paths;
use solarsound::player::PlaybackState;

use super::{accent, text_muted, text_primary, SolarSoundApp};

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
                let result =
                    find_lyrics(track, cache.as_deref(), &query).map_err(|error| error.to_string());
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

    /// Lance la recherche si le morceau a changé et lit la réponse arrivée.
    pub(super) fn refresh_lyrics(&mut self) {
        let Some((path, query)) = self.lyrics_target() else {
            self.lyrics.key = None;
            self.lyrics.status = Status::Idle;
            return;
        };
        if self.lyrics.key.as_ref() != Some(&(path.clone(), query.clone())) {
            self.start_lyrics_search(path, query);
        }
        self.poll_lyrics();
    }

    /// Paroles trouvées pour le morceau courant.
    pub(super) fn synced_lyrics(&self) -> Option<&Lyrics> {
        match &self.lyrics.status {
            Status::Done(lyrics) => lyrics.as_ref(),
            _ => None,
        }
    }

    /// Message à afficher tant qu'il n'y a pas de paroles.
    pub(super) fn lyrics_status_text(&self) -> &'static str {
        match self.lyrics.status {
            Status::Idle => "Lance un morceau pour voir ses paroles",
            Status::Loading(_) => "Recherche des paroles…",
            Status::Failed(_) => "Recherche des paroles impossible",
            Status::Done(_) => "Aucune parole trouvée",
        }
    }

    /// Position corrigée du décalage réglé dans l'onglet.
    pub(super) fn shifted_position(&self, position: Duration) -> Duration {
        shift(position, self.lyrics.offset)
    }

    /// Reprend la musique au début de la ligne de paroles choisie.
    pub(super) fn play_from_lyric(&mut self, start: Duration) {
        let target = seek_target(start, self.lyrics.offset);
        match self.playback_state {
            PlaybackState::Playing => self.seek_to(target),
            PlaybackState::Paused => {
                self.seek_to(target);
                self.toggle_playback();
            }
            PlaybackState::Loading => {}
            PlaybackState::Stopped | PlaybackState::Finished => {
                if let Some(index) = self.current_index.or(self.selected_index) {
                    // `play_index` démarre alors à cette position.
                    self.selected_index = Some(index);
                    self.position = target;
                    self.resume_position_pending = true;
                    self.play_index(index);
                }
            }
        }
    }

    pub(super) fn draw_lyrics_tab(&mut self, ui: &mut Ui) {
        let Some((path, query)) = self.lyrics_target() else {
            message(ui, "Lance un morceau pour voir ses paroles.");
            return;
        };
        if ui.button("Karaoké plein écran").clicked() {
            self.open_karaoke(ui.ctx());
        }
        // La recherche ne part que si l'onglet ou le karaoké est ouvert.
        if self.lyrics.key.as_ref() != Some(&(path, query)) {
            self.refresh_lyrics();
        }
        self.poll_lyrics();

        // La position n'a de sens que si ce morceau est chargé dans le lecteur.
        let playing = self.current_index.is_some() && self.playback_state != PlaybackState::Stopped;
        let position = self.position;
        let mut retry = false;
        let mut clicked = None;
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
                clicked = synced_view(ui, lines, current, changed).map(|i| lines[i].start);
            }
        }
        if retry {
            self.lyrics.key = None;
        }
        if let Some(start) = clicked {
            self.play_from_lyric(start);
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

/// Position à demander au lecteur pour entendre la ligne datée `start`
/// (l'inverse de `shift`), avec une petite marge pour tomber dedans.
fn seek_target(start: Duration, offset: f32) -> Duration {
    shift(start + Duration::from_millis(10), -offset)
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

/// Renvoie la ligne sur laquelle on a cliqué.
fn synced_view(
    ui: &mut Ui,
    lines: &[LyricLine],
    current: Option<usize>,
    scroll: bool,
) -> Option<usize> {
    let mut clicked = None;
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
                    let rich = if current == Some(index) {
                        RichText::new(text).size(22.0).color(accent()).strong()
                    } else {
                        RichText::new(text).size(16.0).color(text_primary())
                    };
                    let response = ui
                        .add(
                            egui::Label::new(rich)
                                .selectable(false)
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Écouter à partir d'ici");
                    if response.hovered() {
                        let under = response.rect.bottom();
                        ui.painter().hline(
                            response.rect.x_range(),
                            under,
                            egui::Stroke::new(1.0_f32, accent()),
                        );
                    }
                    if response.clicked() {
                        clicked = Some(index);
                    }
                    if scroll && current == Some(index) {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            });
            ui.add_space(margin);
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_a_line_lands_on_it_whatever_the_offset() {
        let start = Duration::from_secs(30);
        for offset in [-1.5, 0.0, 2.0] {
            let shown = shift(seek_target(start, offset), offset);
            assert!(shown >= start && shown < start + Duration::from_millis(50));
        }
    }
}

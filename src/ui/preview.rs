//! Aperçu au survol : après une demi-seconde sur un morceau, on l'écoute depuis
//! le milieu avec un second lecteur, pendant que la musique principale attend.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Rect};
use solarsound::audio::SpatialConfig;
use solarsound::player::{PlaybackState, PlayerController, PlayerEvent};

use super::{accent, SolarSoundApp};

const HOVER_DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Preview {
    /// Créé au premier aperçu.
    player: Option<PlayerController>,
    /// Morceau survolé pendant l'image en cours, avec sa durée en secondes.
    pub(super) hover_now: Option<(PathBuf, f64)>,
    hovered: Option<(PathBuf, Instant)>,
    /// Morceau dont l'aperçu a été lancé.
    started: Option<PathBuf>,
    playing: bool,
    /// Durée inconnue au départ : se placer au milieu dès qu'elle arrive.
    seek_middle: bool,
    /// La musique principale a été mise en pause par l'aperçu.
    resume_main: bool,
}

impl Preview {
    pub(super) fn is_playing(&self, path: &str) -> bool {
        self.playing && self.started.as_deref() == Some(std::path::Path::new(path))
    }

    fn silence(&mut self) {
        if self.started.take().is_some() {
            if let Some(player) = &self.player {
                let _ = player.stop();
            }
        }
        self.playing = false;
        self.seek_middle = false;
    }
}

/// Petit égaliseur animé, à côté du morceau en cours d'aperçu.
pub(super) fn paint_bars(ui: &egui::Ui, area: Rect) {
    let time = ui.input(|input| input.time) as f32;
    for bar in 0..4 {
        let wave = (time * (7.0 + bar as f32 * 1.7) + bar as f32 * 1.9).sin();
        let height = area.height() * (0.3 + 0.7 * wave.abs());
        let left = area.left() + bar as f32 * 5.0;
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(left, area.bottom() - height), vec2(3.0, height)),
            1.0,
            accent(),
        );
    }
}

impl SolarSoundApp {
    /// Arrête l'aperçu. `resume` relance la musique qu'il avait mise en pause.
    pub(super) fn stop_preview(&mut self, resume: bool) {
        self.preview.silence();
        self.preview.hovered = None;
        self.preview.hover_now = None;
        if std::mem::take(&mut self.preview.resume_main) && resume {
            if let Err(error) = self.player.resume() {
                self.error_message = Some(format!("reprise impossible : {error}"));
            }
        }
    }

    /// À appeler à chaque image, après le dessin.
    pub(super) fn update_preview(&mut self, context: &egui::Context) {
        let Some((path, duration)) = self.preview.hover_now.take() else {
            // Plus rien n'est survolé : la musique principale reprend.
            self.stop_preview(true);
            return;
        };
        let since = match &self.preview.hovered {
            Some((current, since)) if *current == path => *since,
            _ => {
                // Autre morceau : on se tait, la musique principale attend.
                self.preview.silence();
                let now = Instant::now();
                self.preview.hovered = Some((path.clone(), now));
                now
            }
        };

        if since.elapsed() < HOVER_DELAY {
            context.request_repaint_after(HOVER_DELAY - since.elapsed());
            return;
        }
        if self.preview.started.as_ref() != Some(&path) {
            self.start_preview(path, duration);
        }
        self.poll_preview();
        context.request_repaint_after(Duration::from_millis(40));
    }

    fn start_preview(&mut self, path: PathBuf, duration: f64) {
        // Marqué comme lancé même en cas d'échec, pour ne pas réessayer en boucle.
        self.preview.started = Some(path.clone());
        if self.preview.player.is_none() {
            match PlayerController::new() {
                Ok(player) => self.preview.player = Some(player),
                Err(error) => {
                    self.error_message = Some(format!("aperçu impossible : {error}"));
                    return;
                }
            }
        }
        if self.playback_state == PlaybackState::Playing && !self.preview.resume_main {
            self.preview.resume_main = self.player.pause().is_ok();
        }
        let Some(player) = &self.preview.player else {
            return;
        };
        // Oublie les messages de l'aperçu précédent.
        while player.try_recv_event().is_ok() {}
        let _ = player.set_volume(self.volume);
        let _ = player.set_spatial_config(SpatialConfig::from_session_json(
            &self.session.spatial_config,
        ));
        let middle = Duration::try_from_secs_f64(duration / 2.0).unwrap_or_default();
        self.preview.seek_middle = middle.is_zero();
        if let Err(error) = player.play_file_at(path, middle) {
            self.error_message = Some(format!("aperçu impossible : {error}"));
        }
    }

    fn poll_preview(&mut self) {
        let Some(player) = &self.preview.player else {
            return;
        };
        while let Ok(event) = player.try_recv_event() {
            match event {
                PlayerEvent::Duration(Some(duration)) if self.preview.seek_middle => {
                    self.preview.seek_middle = false;
                    let _ = player.seek(duration / 2);
                }
                PlayerEvent::StateChanged(state) => {
                    self.preview.playing = state == PlaybackState::Playing;
                }
                PlayerEvent::Error(message) => self.error_message = Some(message),
                _ => {}
            }
        }
    }
}

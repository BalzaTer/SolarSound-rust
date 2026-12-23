//! Onglet Vidéo : image décodée par ffmpeg, sous-titres, contrôles et plein
//! écran. Le décodage lui-même est dans `solarsound::video` ; ici on ne fait
//! que choisir l'image à afficher d'après la position du moteur audio (le son
//! est l'horloge) et dessiner.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect, Sense, Stroke, TextureHandle, Ui};
use solarsound::subtitles::{sibling_subtitle_path, Subtitles};
use solarsound::video::{
    self, FfmpegTools, FrameStream, VideoFrame, VideoInfo, FFMPEG_MISSING_MESSAGE,
};

use super::{
    accent, bg, border, format_duration, svg_image, text_muted, text_secondary, PlaybackState,
    SolarSoundApp,
};

/// Vitesses proposées (comme la version Python).
pub(super) const SPEEDS: [f32; 12] = [
    0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 5.0, 8.0, 10.0,
];

/// Délai avant de masquer les contrôles en plein écran.
const CONTROLS_HIDE_DELAY: Duration = Duration::from_secs(3);

/// Vidéo en cours de lecture.
pub(super) struct VideoSession {
    path: PathBuf,
    tools: FfmpegTools,
    info: VideoInfo,
    stream: Option<FrameStream>,
    /// Image décodée mais pas encore à l'heure d'être affichée.
    pending: Option<VideoFrame>,
    texture: Option<TextureHandle>,
    /// Position dans la vidéo au dernier (re)démarrage du son et des images.
    base: Duration,
    speed: f32,
    /// Dernière position connue du moteur et instant de sa réception, pour
    /// avancer l'horloge entre deux évènements de position.
    anchor: Option<(Instant, Duration)>,
    subtitles: Subtitles,
}

impl VideoSession {
    fn restart_stream(&mut self, position: Duration, speed: f32) {
        self.base = position;
        self.speed = speed;
        self.anchor = None;
        self.pending = None;
        self.stream = FrameStream::start(
            &self.tools,
            &self.path,
            position,
            &self.info,
            video::DEFAULT_MAX_WIDTH,
        )
        .ok();
    }

    fn drop_stream(&mut self) {
        self.stream = None;
        self.pending = None;
        self.anchor = None;
    }
}

/// Position dans la vidéo : le moteur audio compte en temps réel depuis `base`
/// (la position où le son a été relancé), la vidéo avance `speed` fois plus vite.
fn media_position(base: Duration, engine_position: Duration, speed: f32) -> Duration {
    base + engine_position
        .saturating_sub(base)
        .mul_f64(f64::from(speed))
}

impl SolarSoundApp {
    // ───────────────────────── Cycle de vie ─────────────────────────

    /// Prépare la lecture d'une vidéo à partir de `start` (le son est lancé
    /// ensuite par le moteur audio, qui ouvre le fichier avec ffmpeg).
    pub(super) fn begin_video(&mut self, path: &Path, start: Duration) -> Result<(), String> {
        let tools = FfmpegTools::locate().ok_or_else(|| FFMPEG_MISSING_MESSAGE.to_owned())?;
        let info =
            video::probe(&tools, path).map_err(|error| format!("vidéo illisible : {error}"))?;
        video::set_audio_speed(self.video_speed);
        let subtitles = sibling_subtitle_path(path)
            .and_then(|subtitle_path| Subtitles::load(&subtitle_path).ok())
            .unwrap_or_default();
        let mut session = VideoSession {
            path: path.to_path_buf(),
            tools,
            info: info.clone(),
            stream: None,
            pending: None,
            texture: None,
            base: start,
            speed: self.video_speed,
            anchor: None,
            subtitles,
        };
        session.restart_stream(start, self.video_speed);
        if session.stream.is_none() {
            return Err("impossible de lancer ffmpeg pour décoder la vidéo".to_owned());
        }
        self.measured_duration = Some(info.duration);
        self.duration = Some(info.duration);
        self.video = Some(session);
        // Comme en Python : lancer une vidéo affiche l'onglet Vidéo.
        self.selected_tab = 1;
        Ok(())
    }

    /// Le lecteur s'est arrêté ou la vidéo est finie : on libère ffmpeg.
    pub(super) fn video_playback_ended(&mut self) {
        if let Some(session) = &mut self.video {
            session.drop_stream();
        }
    }

    /// Repart de `position` pour les images (le son est relancé par `seek`).
    pub(super) fn restart_video_at(&mut self, position: Duration) {
        let speed = self.video_speed;
        if let Some(session) = &mut self.video {
            session.restart_stream(position, speed);
        }
    }

    /// Position dans la vidéo d'après celle du moteur audio, qui avance en
    /// « temps réel » alors que la vidéo avance `speed` fois plus vite.
    pub(super) fn video_media_position(&mut self, engine_position: Duration) -> Duration {
        let Some(session) = &mut self.video else {
            return engine_position;
        };
        let mapped = media_position(session.base, engine_position, session.speed);
        session.anchor = Some((Instant::now(), mapped));
        mapped
    }

    pub(super) fn set_video_speed(&mut self, speed: f32) {
        self.video_speed = speed;
        video::set_audio_speed(speed);
        if self.video.is_some()
            && matches!(
                self.playback_state,
                PlaybackState::Playing | PlaybackState::Paused
            )
        {
            // Son et images repartent de la position courante à la nouvelle vitesse.
            self.seek_to(self.position);
        }
    }

    /// Image précédente / suivante (la lecture est mise en pause).
    pub(super) fn step_video(&mut self, forward: bool) {
        let Some(session) = &self.video else {
            return;
        };
        if !matches!(
            self.playback_state,
            PlaybackState::Playing | PlaybackState::Paused
        ) {
            return;
        }
        let step = Duration::from_secs_f64(1.0 / session.info.fps);
        let mut target = if forward {
            self.position + step
        } else {
            self.position.saturating_sub(step)
        };
        if let Some(duration) = self.duration {
            target = target.min(duration.saturating_sub(step));
        }
        if self.playback_state == PlaybackState::Playing {
            let _ = self.player.pause();
            self.playback_state = PlaybackState::Paused;
        }
        self.seek_to(target);
    }

    pub(super) fn toggle_video_fullscreen(&mut self, context: &egui::Context) {
        if self.video.is_none() && !self.video_fullscreen {
            return;
        }
        self.video_fullscreen = !self.video_fullscreen;
        self.video_controls_until = Instant::now() + CONTROLS_HIDE_DELAY;
        context.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.video_fullscreen));
    }

    fn load_subtitles_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Sous-titres (*.srt, *.vtt)", &["srt", "vtt"])
            .add_filter("Tous les fichiers", &["*"])
            .set_title("Charger des sous-titres")
            .pick_file()
        else {
            return;
        };
        match Subtitles::load(&path) {
            Ok(subtitles) if subtitles.is_empty() => {
                self.error_message = Some("aucune réplique trouvée dans ce fichier".to_owned());
            }
            Ok(subtitles) => {
                if let Some(session) = &mut self.video {
                    session.subtitles = subtitles;
                }
            }
            Err(error) => {
                self.error_message = Some(format!("sous-titres illisibles : {error}"));
            }
        }
    }

    // ───────────────────────── Images ─────────────────────────

    /// Horloge de la vidéo : position du moteur audio, avancée entre deux
    /// évènements pour que l'image ne saute pas.
    fn video_clock(&self) -> Duration {
        let Some(session) = &self.video else {
            return self.position;
        };
        match (session.anchor, self.playback_state) {
            (Some((instant, position)), PlaybackState::Playing) => {
                position
                    + instant
                        .elapsed()
                        .min(Duration::from_millis(250))
                        .mul_f64(f64::from(session.speed))
            }
            _ => self.position,
        }
    }

    /// Affiche l'image qui correspond à l'horloge (les images en retard sont
    /// sautées).
    pub(super) fn update_video_frame(&mut self, context: &egui::Context) {
        let clock = self.video_clock();
        let playing = self.playback_state == PlaybackState::Playing;
        let Some(session) = &mut self.video else {
            return;
        };
        let Some(stream) = &session.stream else {
            return;
        };
        let mut to_show: Option<VideoFrame> = None;
        loop {
            let frame = match session.pending.take() {
                Some(frame) => frame,
                None => match stream.try_recv() {
                    Ok(frame) => frame,
                    Err(_) => break,
                },
            };
            if frame.pts <= clock {
                to_show = Some(frame);
            } else {
                session.pending = Some(frame);
                break;
            }
        }
        if let Some(frame) = to_show {
            let image =
                egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
            match &mut session.texture {
                Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                None => {
                    session.texture = Some(context.load_texture(
                        "video-frame",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }
        if playing {
            context.request_repaint_after(Duration::from_millis(8));
        }
    }

    // ───────────────────────── Dessin ─────────────────────────

    /// Image (ou emplacement vide) et sous-titres dans `rect`.
    fn paint_video_surface(&self, ui: &Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::BLACK);
        let Some(session) = &self.video else {
            self.paint_video_placeholder(ui, rect, None);
            return;
        };
        let Some(texture) = &session.texture else {
            self.paint_video_placeholder(ui, rect, Some("Chargement de la vidéo…"));
            return;
        };
        let size = texture.size_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let fitted = Rect::from_center_size(rect.center(), size * scale);
        painter.image(
            texture.id(),
            fitted,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if let Some(text) = session.subtitles.text_at(self.video_clock()) {
            let font = FontId::proportional((fitted.height() / 16.0).clamp(15.0, 42.0));
            let galley =
                painter.layout(text.to_owned(), font, Color32::WHITE, fitted.width() * 0.9);
            let top_left = pos2(
                fitted.center().x - galley.size().x / 2.0,
                fitted.bottom() - galley.size().y - fitted.height() * 0.05,
            );
            // Contour noir pour rester lisible sur toutes les images.
            for (dx, dy) in [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)] {
                painter.galley_with_override_text_color(
                    top_left + vec2(dx, dy),
                    galley.clone(),
                    Color32::BLACK,
                );
            }
            painter.galley(top_left, galley, Color32::WHITE);
        }
    }

    fn paint_video_placeholder(&self, ui: &Ui, rect: Rect, message: Option<&str>) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, bg());
        let icon_rect = Rect::from_center_size(
            pos2(rect.center().x, rect.center().y - 38.0),
            vec2(40.0, 40.0),
        );
        svg_image(
            "video.svg",
            include_bytes!("../../assets/icons/video.svg"),
            40.0,
            text_muted(),
        )
        .paint_at(ui, icon_rect);
        painter.text(
            pos2(rect.center().x, rect.center().y + 4.0),
            egui::Align2::CENTER_CENTER,
            "Lecteur vidéo",
            FontId::proportional(19.0),
            text_secondary(),
        );
        painter.text(
            pos2(rect.center().x, rect.center().y + 28.0),
            egui::Align2::CENTER_CENTER,
            message.unwrap_or("Ajoute une vidéo à la liste de lecture et lance-la."),
            FontId::proportional(12.0),
            text_muted(),
        );
    }

    pub(super) fn draw_video_tab(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let height = (ui.available_height() - 64.0).clamp(180.0, 520.0);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width() - 2.0, height), Sense::click());
        self.paint_video_surface(ui, rect);
        ui.painter()
            .rect_stroke(rect, 0.0, Stroke::new(1.0, border()));
        if response.double_clicked() {
            self.toggle_video_fullscreen(ui.ctx());
        } else if response.clicked() && self.video.is_some() {
            self.toggle_playback();
        }
        self.handle_video_keys(ui.ctx());
        self.draw_video_controls(ui);
    }

    fn handle_video_keys(&mut self, context: &egui::Context) {
        if context.wants_keyboard_input() {
            return;
        }
        let (fullscreen, forward, backward) = context.input(|input| {
            (
                input.key_pressed(egui::Key::F),
                input.key_pressed(egui::Key::Period),
                input.key_pressed(egui::Key::Comma),
            )
        });
        if fullscreen {
            self.toggle_video_fullscreen(context);
        }
        if forward {
            self.step_video(true);
        }
        if backward {
            self.step_video(false);
        }
    }

    fn video_icon_button(ui: &mut Ui, name: &'static str, bytes: &'static [u8], tip: &str) -> bool {
        ui.add(
            egui::Button::image(svg_image(name, bytes, 16.0, accent())).min_size(vec2(32.0, 28.0)),
        )
        .on_hover_text(tip)
        .clicked()
    }

    fn draw_video_controls(&mut self, ui: &mut Ui) {
        let has_video = self.video.is_some();
        let playing = self.playback_state == PlaybackState::Playing;
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            if Self::video_icon_button(
                ui,
                "preview.svg",
                include_bytes!("../../assets/icons/preview.svg"),
                "Précédent",
            ) {
                self.previous_track();
            }
            if ui
                .add_enabled(
                    has_video,
                    egui::Button::new("◁|").min_size(vec2(32.0, 28.0)),
                )
                .on_hover_text("Image précédente  ( , )")
                .clicked()
            {
                self.step_video(false);
            }
            if Self::video_icon_button(
                ui,
                "stop.svg",
                include_bytes!("../../assets/icons/stop.svg"),
                "Stop",
            ) {
                self.stop_playback();
            }
            let (play_name, play_bytes): (&'static str, &'static [u8]) = if playing {
                ("pause.svg", include_bytes!("../../assets/icons/pause.svg"))
            } else {
                ("play.svg", include_bytes!("../../assets/icons/play.svg"))
            };
            if Self::video_icon_button(ui, play_name, play_bytes, "Lecture / Pause") {
                self.toggle_playback();
            }
            if ui
                .add_enabled(
                    has_video,
                    egui::Button::new("|▷").min_size(vec2(32.0, 28.0)),
                )
                .on_hover_text("Image suivante  ( . )")
                .clicked()
            {
                self.step_video(true);
            }
            if Self::video_icon_button(
                ui,
                "next.svg",
                include_bytes!("../../assets/icons/next.svg"),
                "Suivant",
            ) {
                self.next_track();
            }
            let duration = self.duration.unwrap_or_default();
            ui.label(
                egui::RichText::new(format!(
                    "{} / {}",
                    format_duration(self.position),
                    format_duration(duration)
                ))
                .size(12.0),
            );
            // Barre de position : prend la place restante moins les boutons de droite.
            let right_side = 190.0;
            ui.spacing_mut().slider_width = (ui.available_width() - right_side).max(60.0);
            self.draw_video_seek_slider(ui, has_video);
            let mut speed = self.video_speed;
            egui::ComboBox::from_id_salt("video-speed")
                .width(64.0)
                .selected_text(format!("{speed}×"))
                .show_ui(ui, |ui| {
                    for candidate in SPEEDS {
                        ui.selectable_value(&mut speed, candidate, format!("{candidate}×"));
                    }
                });
            if (speed - self.video_speed).abs() > f32::EPSILON {
                self.set_video_speed(speed);
            }
            if ui
                .add_enabled(
                    has_video,
                    egui::Button::new("CC").min_size(vec2(32.0, 28.0)),
                )
                .on_hover_text("Charger des sous-titres (.srt, .vtt)")
                .clicked()
            {
                self.load_subtitles_dialog();
            }
            if ui
                .add_enabled(has_video, egui::Button::new("⛶").min_size(vec2(32.0, 28.0)))
                .on_hover_text("Plein écran  ( F )")
                .clicked()
            {
                self.toggle_video_fullscreen(ui.ctx());
            }
        });
    }

    fn draw_video_seek_slider(&mut self, ui: &mut Ui, enabled: bool) {
        let duration = self.duration.unwrap_or_default().as_secs_f64();
        let current = if duration > 0.0 {
            (self.position.as_secs_f64() / duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let mut value = self.video_seek_drag.unwrap_or(current);
        let response = ui.add_enabled(
            enabled && duration > 0.0,
            egui::Slider::new(&mut value, 0.0..=1.0).show_value(false),
        );
        if response.changed() {
            self.video_seek_drag = Some(value);
        }
        if response.drag_stopped() || response.clicked() {
            if let Some(fraction) = self.video_seek_drag.take() {
                self.seek_to(Duration::from_secs_f64(f64::from(fraction) * duration));
            }
        }
    }

    // ───────────────────────── Plein écran ─────────────────────────

    pub(super) fn draw_video_fullscreen(&mut self, context: &egui::Context) {
        let (moved, escape, space, step_forward, step_backward, toggle, skip) =
            context.input(|input| {
                let skip = i64::from(input.key_pressed(egui::Key::ArrowRight))
                    - i64::from(input.key_pressed(egui::Key::ArrowLeft));
                (
                    input.pointer.delta() != egui::Vec2::ZERO || input.pointer.any_pressed(),
                    input.key_pressed(egui::Key::Escape),
                    input.key_pressed(egui::Key::Space),
                    input.key_pressed(egui::Key::Period),
                    input.key_pressed(egui::Key::Comma),
                    input.key_pressed(egui::Key::F),
                    skip,
                )
            });
        if moved {
            self.video_controls_until = Instant::now() + CONTROLS_HIDE_DELAY;
        }
        if escape || toggle || self.video.is_none() {
            self.toggle_video_fullscreen(context);
            return;
        }
        if space {
            self.toggle_playback();
        }
        if skip != 0 {
            // ← / → : 5 secondes, comme « Avancer / Reculer de 5 secondes ».
            let step = Duration::from_secs(5);
            let target = if skip > 0 {
                self.position + step
            } else {
                self.position.saturating_sub(step)
            };
            let target = self
                .duration
                .map_or(target, |duration| target.min(duration));
            self.seek_to(target);
            self.video_controls_until = Instant::now() + CONTROLS_HIDE_DELAY;
        }
        if step_forward {
            self.step_video(true);
        }
        if step_backward {
            self.step_video(false);
        }
        let show_controls = Instant::now() < self.video_controls_until;
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(Color32::BLACK))
            .show(context, |ui| {
                let rect = ui.max_rect();
                let response = ui.allocate_rect(rect, Sense::click());
                self.paint_video_surface(ui, rect);
                if response.double_clicked() {
                    self.toggle_video_fullscreen(ui.ctx());
                    return;
                }
                if response.clicked() {
                    self.toggle_playback();
                }
                if !show_controls {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                    return;
                }
                let bar = Rect::from_min_max(
                    pos2(rect.left(), rect.bottom() - 56.0),
                    pos2(rect.right(), rect.bottom()),
                );
                ui.painter()
                    .rect_filled(bar, 0.0, Color32::from_black_alpha(170));
                let mut bar_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(bar.shrink2(vec2(16.0, 10.0)))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                self.draw_video_controls(&mut bar_ui);
            });
        context.request_repaint_after(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_position_follows_the_speed_from_the_restart_point() {
        let base = Duration::from_secs(100);
        // Vitesse normale : la position du moteur est celle de la vidéo.
        assert_eq!(
            media_position(base, Duration::from_secs(103), 1.0),
            Duration::from_secs(103)
        );
        // 2× : 3 s de son réel = 6 s de film depuis le point de relance.
        assert_eq!(
            media_position(base, Duration::from_secs(103), 2.0),
            Duration::from_secs(106)
        );
        // 0,5× : la vidéo avance moitié moins vite.
        assert_eq!(
            media_position(base, Duration::from_secs(104), 0.5),
            Duration::from_secs(102)
        );
        // Évènement en retard d'avant la relance : on ne recule jamais sous `base`.
        assert_eq!(media_position(base, Duration::from_secs(90), 2.0), base);
    }

    #[test]
    fn speeds_include_normal_speed_and_stay_sorted() {
        assert!(SPEEDS.contains(&1.0));
        assert!(SPEEDS.windows(2).all(|pair| pair[0] < pair[1]));
    }
}

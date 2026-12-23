use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::audio::{AudioEngine, AudioResult, SpatialConfig, VisualTap};

const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackState {
    Stopped,
    Loading,
    Playing,
    Paused,
    Finished,
}

#[derive(Debug, PartialEq)]
pub enum PlayerEvent {
    StateChanged(PlaybackState),
    Position(Duration),
    Duration(Option<Duration>),
    Error(String),
}

enum PlayerCommand {
    Play { path: PathBuf, position: Duration },
    Pause,
    Resume,
    Stop,
    Seek(Duration),
    SetVolume(f32),
    SetSpatial(SpatialConfig),
    Shutdown,
}

pub struct PlayerController {
    commands: Sender<PlayerCommand>,
    events: Receiver<PlayerEvent>,
    worker: Option<JoinHandle<()>>,
    visual_tap: Arc<VisualTap>,
}

trait PlaybackBackend {
    fn play_file(&mut self, path: &Path, position: Duration) -> AudioResult<()>;
    fn pause(&self);
    fn resume(&self);
    fn stop(&mut self) -> AudioResult<()>;
    fn set_volume(&self, volume: f32);
    fn set_spatial_config(&self, config: SpatialConfig) -> AudioResult<()>;
    fn take_error(&self) -> Option<String>;
    fn position(&self) -> Option<Duration>;
    fn duration(&self) -> Option<Duration>;
    fn seek(&mut self, position: Duration) -> AudioResult<()>;
    fn is_finished(&self) -> bool;
}

impl PlaybackBackend for AudioEngine {
    fn play_file(&mut self, path: &Path, position: Duration) -> AudioResult<()> {
        AudioEngine::play_file_at(self, path, position)
    }

    fn pause(&self) {
        AudioEngine::pause(self);
    }

    fn resume(&self) {
        AudioEngine::resume(self);
    }

    fn stop(&mut self) -> AudioResult<()> {
        AudioEngine::stop(self)
    }

    fn set_volume(&self, volume: f32) {
        AudioEngine::set_volume(self, volume);
    }

    fn set_spatial_config(&self, config: SpatialConfig) -> AudioResult<()> {
        AudioEngine::set_spatial_config(self, config)
    }

    fn take_error(&self) -> Option<String> {
        AudioEngine::take_error(self)
    }

    fn position(&self) -> Option<Duration> {
        AudioEngine::position(self)
    }

    fn duration(&self) -> Option<Duration> {
        AudioEngine::duration(self)
    }

    fn seek(&mut self, position: Duration) -> AudioResult<()> {
        AudioEngine::seek(self, position)
    }

    fn is_finished(&self) -> bool {
        AudioEngine::is_finished(self)
    }
}

impl PlayerController {
    pub fn new() -> io::Result<Self> {
        let (command_sender, command_receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        let visual_tap = Arc::new(VisualTap::new());
        let engine = AudioEngine::with_visual_tap(Arc::clone(&visual_tap));
        let worker = thread::Builder::new()
            .name("solarsound-player".to_owned())
            .spawn(move || run_player(command_receiver, event_sender, engine))?;
        Ok(Self {
            commands: command_sender,
            events: event_receiver,
            worker: Some(worker),
            visual_tap,
        })
    }

    pub fn play_file(&self, path: PathBuf) -> io::Result<()> {
        self.play_file_at(path, Duration::ZERO)
    }

    pub fn play_file_at(&self, path: PathBuf, position: Duration) -> io::Result<()> {
        self.send(PlayerCommand::Play { path, position })
    }

    pub fn pause(&self) -> io::Result<()> {
        self.send(PlayerCommand::Pause)
    }

    pub fn resume(&self) -> io::Result<()> {
        self.send(PlayerCommand::Resume)
    }

    pub fn seek(&self, position: Duration) -> io::Result<()> {
        self.send(PlayerCommand::Seek(position))
    }

    pub fn stop(&self) -> io::Result<()> {
        self.send(PlayerCommand::Stop)
    }

    pub fn set_volume(&self, volume: f32) -> io::Result<()> {
        self.send(PlayerCommand::SetVolume(volume))
    }

    /// Envoie au moteur la configuration 5.1 (gains par canal, doublement
    /// avant → surround, phase, LFE, stéréo…). Elle s'applique immédiatement,
    /// même pendant la lecture, et reste valable pour les pistes suivantes.
    pub fn set_spatial_config(&self, config: SpatialConfig) -> io::Result<()> {
        self.send(PlayerCommand::SetSpatial(config))
    }

    /// Derniers échantillons joués, pour l'animation solaire.
    pub fn visual_tap(&self) -> &VisualTap {
        &self.visual_tap
    }

    pub fn try_recv_event(&self) -> Result<PlayerEvent, TryRecvError> {
        self.events.try_recv()
    }

    fn send(&self, command: PlayerCommand) -> io::Result<()> {
        self.commands.send(command).map_err(|_| {
            io::Error::new(io::ErrorKind::BrokenPipe, "le thread du lecteur est arrêté")
        })
    }
}

impl Drop for PlayerController {
    fn drop(&mut self) {
        let _ = self.commands.send(PlayerCommand::Shutdown);
        if self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err())
        {
            eprintln!("le thread du lecteur SolarSound s’est terminé anormalement");
        }
    }
}

fn run_player<B: PlaybackBackend>(
    commands: Receiver<PlayerCommand>,
    events: Sender<PlayerEvent>,
    mut engine: B,
) {
    let mut state = PlaybackState::Stopped;
    let mut volume = 1.0;

    loop {
        match commands.recv_timeout(EVENT_POLL_INTERVAL) {
            Ok(PlayerCommand::Play { path, position }) => {
                if !emit(&events, PlayerEvent::StateChanged(PlaybackState::Loading)) {
                    break;
                }
                match engine.play_file(&path, position) {
                    Ok(()) => {
                        engine.set_volume(volume);
                        if !emit(&events, PlayerEvent::Duration(engine.duration())) {
                            break;
                        }
                        state = PlaybackState::Playing;
                        if !emit(&events, PlayerEvent::StateChanged(state)) {
                            break;
                        }
                    }
                    Err(error) => {
                        if let Err(stop_error) = engine.stop() {
                            if !emit(
                                &events,
                                PlayerEvent::Error(format!(
                                    "arrêt après échec de lecture : {stop_error}"
                                )),
                            ) {
                                break;
                            }
                        }
                        state = PlaybackState::Stopped;
                        if !emit(&events, PlayerEvent::StateChanged(state))
                            || !emit(
                                &events,
                                PlayerEvent::Error(format!(
                                    "impossible de lire « {} » : {error}",
                                    path.display()
                                )),
                            )
                        {
                            break;
                        }
                    }
                }
            }
            Ok(PlayerCommand::Pause) if state == PlaybackState::Playing => {
                engine.pause();
                state = PlaybackState::Paused;
                if !emit(&events, PlayerEvent::StateChanged(state)) {
                    break;
                }
            }
            Ok(PlayerCommand::Resume) if state == PlaybackState::Paused => {
                engine.resume();
                state = PlaybackState::Playing;
                if !emit(&events, PlayerEvent::StateChanged(state)) {
                    break;
                }
            }
            Ok(PlayerCommand::Stop) => {
                if let Err(error) = engine.stop() {
                    if !emit(
                        &events,
                        PlayerEvent::Error(format!("impossible d’arrêter le lecteur : {error}")),
                    ) {
                        break;
                    }
                }
                state = PlaybackState::Stopped;
                if !emit(&events, PlayerEvent::StateChanged(state)) {
                    break;
                }
            }
            Ok(PlayerCommand::Seek(position))
                if matches!(state, PlaybackState::Playing | PlaybackState::Paused) =>
            {
                match engine.seek(position) {
                    Ok(()) => {
                        engine.set_volume(volume);
                        if !emit(&events, PlayerEvent::Duration(engine.duration()))
                            || !emit(&events, PlayerEvent::Position(position))
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        let error_message = match engine.stop() {
                            Ok(()) => format!("impossible de déplacer la lecture : {error}"),
                            Err(stop_error) => format!(
                                "impossible de déplacer la lecture : {error}; arrêt impossible : {stop_error}"
                            ),
                        };
                        state = PlaybackState::Stopped;
                        if !emit(&events, PlayerEvent::StateChanged(state))
                            || !emit(&events, PlayerEvent::Error(error_message))
                        {
                            break;
                        }
                    }
                }
            }
            Ok(PlayerCommand::SetVolume(next_volume)) => {
                volume = if next_volume.is_finite() {
                    next_volume.clamp(0.0, 1.25)
                } else {
                    0.0
                };
                engine.set_volume(volume);
            }
            Ok(PlayerCommand::SetSpatial(config)) => {
                if let Err(error) = engine.set_spatial_config(config) {
                    if !emit(
                        &events,
                        PlayerEvent::Error(format!("configuration 5.1 refusée : {error}")),
                    ) {
                        break;
                    }
                }
            }
            Ok(PlayerCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                if let Err(error) = engine.stop() {
                    eprintln!("erreur lors de l’arrêt du lecteur SolarSound : {error}");
                }
                break;
            }
            Ok(PlayerCommand::Pause | PlayerCommand::Resume | PlayerCommand::Seek(_)) => {}
            Err(RecvTimeoutError::Timeout) => {}
        }

        if state == PlaybackState::Playing {
            if let Some(error) = engine.take_error() {
                let message = match engine.stop() {
                    Ok(()) => error,
                    Err(stop_error) => {
                        format!("{error}; arrêt du lecteur impossible : {stop_error}")
                    }
                };
                state = PlaybackState::Stopped;
                if !emit(&events, PlayerEvent::StateChanged(state))
                    || !emit(&events, PlayerEvent::Error(message))
                {
                    break;
                }
            } else if engine.is_finished() {
                state = PlaybackState::Finished;
                if !emit(&events, PlayerEvent::StateChanged(state)) {
                    break;
                }
            } else if let Some(position) = engine.position() {
                if !emit(&events, PlayerEvent::Position(position)) {
                    break;
                }
            }
        }
    }
}

fn emit(events: &Sender<PlayerEvent>, event: PlayerEvent) -> bool {
    events.send(event).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{
        run_player, PlaybackBackend, PlaybackState, PlayerCommand, PlayerController, PlayerEvent,
    };
    use crate::audio::{AudioResult, SpatialConfig};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    struct MockBackend {
        calls: Arc<Mutex<Vec<&'static str>>>,
        play_positions: Arc<Mutex<Vec<Duration>>>,
        fail_to_play: bool,
        runtime_error: Option<String>,
    }

    impl PlaybackBackend for MockBackend {
        fn play_file(&mut self, _path: &Path, position: Duration) -> AudioResult<()> {
            self.calls.lock().unwrap().push("play");
            self.play_positions.lock().unwrap().push(position);
            if self.fail_to_play {
                Err(io::Error::other("aucun périphérique de sortie audio").into())
            } else {
                Ok(())
            }
        }

        fn pause(&self) {
            self.calls.lock().unwrap().push("pause");
        }

        fn resume(&self) {
            self.calls.lock().unwrap().push("resume");
        }

        fn stop(&mut self) -> AudioResult<()> {
            self.calls.lock().unwrap().push("stop");
            Ok(())
        }

        fn set_volume(&self, _volume: f32) {
            self.calls.lock().unwrap().push("volume");
        }

        fn set_spatial_config(&self, config: SpatialConfig) -> AudioResult<()> {
            if config.gain_fl > 2.0 {
                return Err(io::Error::other("gain hors limites").into());
            }
            self.calls.lock().unwrap().push("spatial");
            Ok(())
        }

        fn take_error(&self) -> Option<String> {
            self.runtime_error.clone()
        }

        fn position(&self) -> Option<Duration> {
            Some(Duration::from_secs(3))
        }

        fn duration(&self) -> Option<Duration> {
            Some(Duration::from_secs(180))
        }

        fn seek(&mut self, _position: Duration) -> AudioResult<()> {
            self.calls.lock().unwrap().push("seek");
            Ok(())
        }

        fn is_finished(&self) -> bool {
            false
        }
    }

    #[test]
    fn reports_open_errors_without_accessing_audio_hardware() {
        let player = PlayerController::new().unwrap();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("solarsound-missing-{unique}.wav"));
        assert!(!path.exists());
        player.play_file(PathBuf::from(&path)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_loading = false;
        let mut saw_stopped = false;
        let mut saw_error = false;
        while Instant::now() < deadline && !saw_error {
            match player.try_recv_event() {
                Ok(PlayerEvent::StateChanged(PlaybackState::Loading)) => saw_loading = true,
                Ok(PlayerEvent::StateChanged(PlaybackState::Stopped)) => saw_stopped = true,
                Ok(PlayerEvent::Error(message)) => {
                    assert!(message.contains(&path.display().to_string()));
                    saw_error = true;
                }
                Ok(_) | Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(10)),
                Err(TryRecvError::Disconnected) => panic!("le thread du lecteur s’est arrêté"),
            }
        }

        assert!(saw_loading);
        assert!(saw_stopped);
        assert!(saw_error);
    }

    #[test]
    fn sends_transport_and_volume_commands_to_the_audio_backend() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let play_positions = Arc::new(Mutex::new(Vec::new()));
        let backend = MockBackend {
            calls: Arc::clone(&calls),
            play_positions: Arc::clone(&play_positions),
            fail_to_play: false,
            runtime_error: None,
        };
        let (command_sender, command_receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        let worker = thread::spawn(move || run_player(command_receiver, event_sender, backend));

        command_sender
            .send(PlayerCommand::Play {
                path: PathBuf::from("track.wav"),
                position: Duration::from_secs(8),
            })
            .unwrap();
        assert_state(&event_receiver, PlaybackState::Loading);
        assert_eq!(
            receive_event(&event_receiver),
            PlayerEvent::Duration(Some(Duration::from_secs(180)))
        );
        assert_state(&event_receiver, PlaybackState::Playing);
        command_sender.send(PlayerCommand::Pause).unwrap();
        assert_state(&event_receiver, PlaybackState::Paused);
        command_sender.send(PlayerCommand::Resume).unwrap();
        assert_state(&event_receiver, PlaybackState::Playing);
        command_sender
            .send(PlayerCommand::Seek(Duration::from_secs(12)))
            .unwrap();
        receive_expected_event(
            &event_receiver,
            PlayerEvent::Duration(Some(Duration::from_secs(180))),
        );
        receive_expected_event(
            &event_receiver,
            PlayerEvent::Position(Duration::from_secs(12)),
        );
        command_sender.send(PlayerCommand::Pause).unwrap();
        assert_state(&event_receiver, PlaybackState::Paused);
        command_sender
            .send(PlayerCommand::Seek(Duration::from_secs(15)))
            .unwrap();
        receive_expected_event(
            &event_receiver,
            PlayerEvent::Position(Duration::from_secs(15)),
        );
        command_sender.send(PlayerCommand::Resume).unwrap();
        assert_state(&event_receiver, PlaybackState::Playing);
        command_sender.send(PlayerCommand::SetVolume(0.35)).unwrap();
        command_sender.send(PlayerCommand::Stop).unwrap();
        assert_state(&event_receiver, PlaybackState::Stopped);
        command_sender.send(PlayerCommand::Shutdown).unwrap();
        worker.join().unwrap();

        let calls = calls.lock().unwrap();
        assert!(calls.contains(&"play"));
        assert!(calls.contains(&"pause"));
        assert!(calls.contains(&"resume"));
        assert!(calls.contains(&"seek"));
        assert!(calls.contains(&"volume"));
        assert!(calls.contains(&"stop"));
        assert_eq!(*play_positions.lock().unwrap(), [Duration::from_secs(8)]);
    }

    #[test]
    fn forwards_the_spatial_config_and_reports_refusals() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let backend = MockBackend {
            calls: Arc::clone(&calls),
            play_positions: Arc::new(Mutex::new(Vec::new())),
            fail_to_play: false,
            runtime_error: None,
        };
        let (command_sender, command_receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        let worker = thread::spawn(move || run_player(command_receiver, event_sender, backend));

        // Acceptée même à l'arrêt : elle vaudra pour les pistes suivantes.
        command_sender
            .send(PlayerCommand::SetSpatial(SpatialConfig::default()))
            .unwrap();
        command_sender
            .send(PlayerCommand::SetSpatial(SpatialConfig {
                gain_fl: 3.0,
                ..SpatialConfig::default()
            }))
            .unwrap();
        match event_receiver.recv_timeout(Duration::from_secs(2)) {
            Ok(PlayerEvent::Error(message)) => assert!(message.contains("5.1")),
            other => panic!("évènement inattendu : {other:?}"),
        }
        command_sender.send(PlayerCommand::Shutdown).unwrap();
        worker.join().unwrap();
        assert_eq!(*calls.lock().unwrap(), ["spatial", "stop"]);
    }

    #[test]
    fn reports_audio_device_errors_to_the_ui_event_channel() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let backend = MockBackend {
            calls,
            play_positions: Arc::new(Mutex::new(Vec::new())),
            fail_to_play: true,
            runtime_error: None,
        };
        let (command_sender, command_receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        let worker = thread::spawn(move || run_player(command_receiver, event_sender, backend));

        command_sender
            .send(PlayerCommand::Play {
                path: PathBuf::from("track.wav"),
                position: Duration::ZERO,
            })
            .unwrap();
        assert_state(&event_receiver, PlaybackState::Loading);
        assert_state(&event_receiver, PlaybackState::Stopped);
        match receive_event(&event_receiver) {
            PlayerEvent::Error(message) => {
                assert!(message.contains("aucun périphérique de sortie audio"));
            }
            event => panic!("événement d’erreur attendu, reçu : {event:?}"),
        }
        command_sender.send(PlayerCommand::Shutdown).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn stops_playback_and_reports_runtime_audio_errors() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let backend = MockBackend {
            calls: Arc::clone(&calls),
            play_positions: Arc::new(Mutex::new(Vec::new())),
            fail_to_play: false,
            runtime_error: Some("périphérique audio déconnecté".to_owned()),
        };
        let (command_sender, command_receiver) = mpsc::channel();
        let (event_sender, event_receiver) = mpsc::channel();
        let worker = thread::spawn(move || run_player(command_receiver, event_sender, backend));

        command_sender
            .send(PlayerCommand::Play {
                path: PathBuf::from("track.wav"),
                position: Duration::ZERO,
            })
            .unwrap();
        assert_state(&event_receiver, PlaybackState::Loading);
        assert_state(&event_receiver, PlaybackState::Playing);
        assert_state(&event_receiver, PlaybackState::Stopped);
        match receive_event(&event_receiver) {
            PlayerEvent::Error(message) => {
                assert!(message.contains("périphérique audio déconnecté"));
            }
            event => panic!("événement d’erreur attendu, reçu : {event:?}"),
        }
        command_sender.send(PlayerCommand::Shutdown).unwrap();
        worker.join().unwrap();
        assert!(calls.lock().unwrap().contains(&"stop"));
    }

    fn assert_state(events: &Receiver<PlayerEvent>, expected: PlaybackState) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(PlayerEvent::StateChanged(state)) if state == expected => return,
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("le thread du lecteur s’est arrêté avant l’état attendu")
                }
            }
        }
        panic!("état de lecture attendu non reçu : {expected:?}");
    }

    fn receive_event(events: &Receiver<PlayerEvent>) -> PlayerEvent {
        events
            .recv_timeout(Duration::from_secs(2))
            .expect("l’événement du lecteur doit être reçu")
    }

    fn receive_expected_event(events: &Receiver<PlayerEvent>, expected: PlayerEvent) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(event) if event == expected => return,
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("le thread du lecteur s’est arrêté avant l’événement attendu")
                }
            }
        }
        panic!("événement attendu non reçu : {expected:?}");
    }
}

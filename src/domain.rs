use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

fn empty_object() -> Value {
    Value::Object(Default::default())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub bpm: Option<f64>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub energy: Option<f64>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub file_size: Option<u64>,
    #[serde(flatten)]
    pub extra_fields: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistFolder {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub order: i64,
    #[serde(default = "default_true")]
    pub expanded: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(flatten)]
    pub extra_fields: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomPlaylist {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub moods: Vec<String>,
    #[serde(default)]
    pub is_favorites: bool,
    #[serde(default)]
    pub cover_path: String,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub modified_at: String,
    #[serde(flatten)]
    pub extra_fields: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaylistLibrary {
    #[serde(default = "default_playlist_version")]
    pub version: u64,
    #[serde(default)]
    pub playlists: Vec<CustomPlaylist>,
    #[serde(default)]
    pub folders: Vec<PlaylistFolder>,
    #[serde(flatten)]
    pub extra_fields: BTreeMap<String, Value>,
}

impl Default for PlaylistLibrary {
    fn default() -> Self {
        Self {
            version: default_playlist_version(),
            playlists: Vec::new(),
            folders: Vec::new(),
            extra_fields: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    #[serde(default = "default_window_x")]
    pub x: i64,
    #[serde(default = "default_window_y")]
    pub y: i64,
    #[serde(default = "default_window_width")]
    pub width: u32,
    #[serde(default = "default_window_height")]
    pub height: u32,
    #[serde(default)]
    pub screen_name: String,
    #[serde(default)]
    pub maximized: bool,
    #[serde(flatten)]
    pub extra_fields: BTreeMap<String, Value>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: default_window_x(),
            y: default_window_y(),
            width: default_window_width(),
            height: default_window_height(),
            screen_name: String::new(),
            maximized: false,
            extra_fields: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default = "default_session_version")]
    pub version: u64,
    #[serde(default)]
    pub window: WindowState,
    #[serde(default)]
    pub playlist_path: String,
    #[serde(default)]
    pub playlist_tracks: Vec<String>,
    #[serde(default)]
    pub current_index: i64,
    #[serde(default)]
    pub player_position: f64,
    #[serde(default = "default_play_mode")]
    pub play_mode: String,
    #[serde(default = "default_loop_mode")]
    pub loop_mode: String,
    #[serde(default)]
    pub current_tab: i64,
    #[serde(default)]
    pub library_folders: Vec<String>,
    #[serde(default = "default_playlist_view_mode")]
    pub playlist_view_mode: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_volume")]
    pub volume: i64,
    #[serde(default)]
    pub output_device: Option<i64>,
    #[serde(default = "default_progress_style")]
    pub progress_style: String,
    #[serde(default = "empty_object")]
    pub spatial_config: Value,
    #[serde(default = "empty_object")]
    pub equalizer_config: Value,
    #[serde(default = "empty_object")]
    pub normalizer_config: Value,
    #[serde(default = "empty_object")]
    pub vinyl_config: Value,
    #[serde(default = "empty_object")]
    pub shortcuts: Value,
    #[serde(default = "empty_object")]
    pub colors: Value,
    #[serde(default = "empty_object")]
    pub color_presets: Value,
    #[serde(default = "empty_object")]
    pub font_cfg: Value,
    #[serde(default = "empty_object")]
    pub karaoke_config: Value,
    #[serde(default = "default_true")]
    pub visualizer_enabled: bool,
    #[serde(default)]
    pub startup_enabled: bool,
    #[serde(default = "default_startup_mode")]
    pub startup_mode: String,
    #[serde(default)]
    pub startup_value: String,
    #[serde(default = "default_true")]
    pub resume_position_on_startup: bool,
    #[serde(default = "default_position_save_interval")]
    pub position_save_interval_seconds: u64,
    #[serde(default = "empty_object")]
    pub smart_shuffle_config: Value,
    #[serde(flatten)]
    pub extra_fields: BTreeMap<String, Value>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            version: default_session_version(),
            window: WindowState::default(),
            playlist_path: String::new(),
            playlist_tracks: Vec::new(),
            current_index: 0,
            player_position: 0.0,
            play_mode: default_play_mode(),
            loop_mode: default_loop_mode(),
            current_tab: 1,
            library_folders: Vec::new(),
            playlist_view_mode: default_playlist_view_mode(),
            language: default_language(),
            volume: default_volume(),
            output_device: None,
            progress_style: default_progress_style(),
            spatial_config: empty_object(),
            equalizer_config: empty_object(),
            normalizer_config: empty_object(),
            vinyl_config: empty_object(),
            shortcuts: empty_object(),
            colors: empty_object(),
            color_presets: empty_object(),
            font_cfg: empty_object(),
            karaoke_config: empty_object(),
            visualizer_enabled: true,
            startup_enabled: false,
            startup_mode: default_startup_mode(),
            startup_value: String::new(),
            resume_position_on_startup: true,
            position_save_interval_seconds: default_position_save_interval(),
            smart_shuffle_config: empty_object(),
            extra_fields: BTreeMap::new(),
        }
    }
}

impl SessionState {
    pub fn from_json_str(contents: &str) -> serde_json::Result<Self> {
        let mut value: Value = serde_json::from_str(contents)?;
        if let Some(object) = value.as_object_mut() {
            if !object.contains_key("loop_mode") {
                let play_mode = object
                    .get("play_mode")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let loop_mode = if matches!(play_mode, "LOOP_ONE" | "LOOP_ALL") {
                    play_mode
                } else {
                    "OFF"
                };
                object.insert("loop_mode".to_owned(), Value::String(loop_mode.to_owned()));
            }
        }
        serde_json::from_value(value)
    }

    pub fn to_json_string(&self) -> serde_json::Result<String> {
        let mut value = serde_json::to_value(self)?;
        let object = value
            .as_object_mut()
            .expect("serializing SessionState always produces a JSON object");
        let interval = self.position_save_interval_seconds.clamp(1, 30);
        object.insert(
            "position_save_interval_seconds".to_owned(),
            Value::from(interval),
        );
        if self.resume_position_on_startup {
            let saved_position =
                (self.player_position.max(0.0) / interval as f64).floor() * interval as f64;
            object.insert("player_position".to_owned(), Value::from(saved_position));
        } else {
            object.remove("player_position");
        }
        serde_json::to_string_pretty(&value)
    }
}

fn default_true() -> bool {
    true
}

fn default_playlist_version() -> u64 {
    1
}

fn default_session_version() -> u64 {
    2
}

fn default_window_x() -> i64 {
    100
}

fn default_window_y() -> i64 {
    100
}

fn default_window_width() -> u32 {
    1080
}

fn default_window_height() -> u32 {
    720
}

fn default_play_mode() -> String {
    "SEQUENTIAL".to_owned()
}

fn default_loop_mode() -> String {
    "OFF".to_owned()
}

fn default_playlist_view_mode() -> String {
    "tree".to_owned()
}

fn default_language() -> String {
    "fr".to_owned()
}

fn default_volume() -> i64 {
    100
}

fn default_progress_style() -> String {
    "classic".to_owned()
}

fn default_startup_mode() -> String {
    "none".to_owned()
}

fn default_position_save_interval() -> u64 {
    10
}

#[cfg(test)]
mod tests {
    use super::{PlaylistLibrary, SessionState};
    use serde_json::json;

    #[test]
    fn reads_python_playlist_fields_and_preserves_unknown_fields() {
        let input = json!({
            "version": 1,
            "custom_extension": {"enabled": true},
            "playlists": [{
                "id": "playlist-1",
                "name": "Favoris",
                "moods": ["Chill"],
                "is_favorites": true,
                "cover_path": "cover.jpg",
                "tracks": [{
                    "path": "D:/Music/track.mp3",
                    "title": "Track",
                    "artist": "Artist",
                    "album": "Album",
                    "duration": 120.5,
                    "bpm": 95.0,
                    "key": "C",
                    "energy": 0.7,
                    "genre": "Soul",
                    "file_size": 1024,
                    "python_extension": "kept"
                }],
                "folder_id": null,
                "order": 2,
                "created_at": "2025-01-01T00:00:00",
                "modified_at": "2025-01-02T00:00:00",
                "playlist_extension": 7
            }],
            "folders": [{
                "id": "folder-1",
                "name": "Collection",
                "order": 0,
                "expanded": false,
                "created_at": "2025-01-01T00:00:00"
            }]
        });

        let library: PlaylistLibrary = serde_json::from_value(input.clone()).unwrap();
        let output = serde_json::to_value(library).unwrap();
        assert_eq!(output, input);
    }

    #[test]
    fn reads_older_session_with_defaults_and_infers_loop_mode() {
        let session = SessionState::from_json_str(
            r#"{"version":1,"play_mode":"LOOP_ALL","window":{"width":1280}}"#,
        )
        .unwrap();

        assert_eq!(session.version, 1);
        assert_eq!(session.window.x, 100);
        assert_eq!(session.window.width, 1280);
        assert_eq!(session.loop_mode, "LOOP_ALL");
        assert_eq!(session.volume, 100);
        assert_eq!(session.player_position, 0.0);
    }

    #[test]
    fn round_trips_session_settings_and_unknown_fields() {
        let input = r#"{
            "version": 2,
            "playlist_tracks": ["D:/Music/a.mp3"],
            "current_index": 0,
            "player_position": 12.5,
            "spatial_config": {"gain_fl": 0.8},
            "future_setting": {"kept": true}
        }"#;
        let session = SessionState::from_json_str(input).unwrap();
        let output: serde_json::Value =
            serde_json::from_str(&session.to_json_string().unwrap()).unwrap();

        assert_eq!(output["playlist_tracks"], json!(["D:/Music/a.mp3"]));
        assert_eq!(output["player_position"], json!(10.0));
        assert_eq!(output["spatial_config"]["gain_fl"], json!(0.8));
        assert_eq!(output["future_setting"]["kept"], json!(true));
        assert_eq!(output["loop_mode"], json!("OFF"));
    }

    #[test]
    fn saves_position_compatibly_with_python_resume_settings() {
        let mut session = SessionState {
            player_position: 29.0,
            position_save_interval_seconds: 10,
            ..SessionState::default()
        };
        let saved: serde_json::Value =
            serde_json::from_str(&session.to_json_string().unwrap()).unwrap();
        assert_eq!(saved["player_position"], json!(20.0));

        session.resume_position_on_startup = false;
        let saved: serde_json::Value =
            serde_json::from_str(&session.to_json_string().unwrap()).unwrap();
        assert!(saved.get("player_position").is_none());
    }

    #[test]
    fn clamps_position_save_interval_when_saving() {
        let session = SessionState {
            position_save_interval_seconds: 0,
            ..SessionState::default()
        };
        let saved: serde_json::Value =
            serde_json::from_str(&session.to_json_string().unwrap()).unwrap();

        assert_eq!(saved["position_save_interval_seconds"], json!(1));
    }
}

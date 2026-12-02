use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;
use solarsound::domain::{CustomPlaylist, PlaylistFolder, PlaylistLibrary, SessionState, Track};
use solarsound::metadata::{decode_cover_art_thumbnail, read_audio_metadata, AudioMetadata};
use solarsound::paths;
use solarsound::persistence::{save_playlists, AppPersistence, LoadedAppState};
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
const MAX_VOLUME_GAIN: f32 = 1.25;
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
const VIDEO_EXTENSIONS: [&str; 12] = [
    "mp4", "mkv", "avi", "mov", "wmv", "m4v", "flv", "webm", "ts", "m2ts", "mpg", "mpeg",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MediaKind {
    Audio,
    Video,
    Unsupported,
}

struct PlaylistPathAvailability {
    paths: Vec<PathBuf>,
    missing: usize,
    videos: usize,
    unsupported: usize,
}

struct FolderScan {
    cancel: Arc<AtomicBool>,
    events: Receiver<FolderScanEvent>,
    worker: Option<JoinHandle<()>>,
    directories_scanned: usize,
    files_found: usize,
    cancel_requested: bool,
}

struct LibraryIndexScan {
    cancel: Arc<AtomicBool>,
    events: Receiver<LibraryIndexEvent>,
    worker: Option<JoinHandle<()>>,
    progress: String,
    cancel_requested: bool,
}

enum FolderScanEvent {
    Progress {
        directories_scanned: usize,
        files_found: usize,
    },
    Finished(io::Result<FolderScanResult>),
}

enum LibraryIndexEvent {
    Progress { message: String },
    Finished(io::Result<LibraryIndexOutcome>),
}

enum FolderScanResult {
    Completed(Vec<PathBuf>),
    Cancelled,
}

enum LibraryIndexOutcome {
    Completed(LibraryIndexResult),
    Cancelled,
}

struct LibraryIndexResult {
    tracks: Vec<Track>,
    duplicate_paths: usize,
    error_count: usize,
    error_details: Vec<String>,
}

enum TrackMetadataRequest {
    Load(PathBuf),
    Shutdown,
}

struct TrackMetadataEvent {
    path: PathBuf,
    result: Result<LoadedTrackMetadata, String>,
}

#[derive(Clone, Debug, Default)]
struct TrackDisplayMetadata {
    title: String,
    artist: String,
    album: String,
    duration: Option<Duration>,
}

struct LoadedTrackMetadata {
    display: TrackDisplayMetadata,
    cover_thumbnail: Option<solarsound::metadata::CoverArtThumbnail>,
    cover_error: Option<String>,
}

struct CachedTrackMetadata {
    display: TrackDisplayMetadata,
    cover: Option<egui::TextureHandle>,
    cover_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum SearchAction {
    PlayTrack(Track),
    PlayCollection { label: String, tracks: Vec<Track> },
    OpenPlaylist(String),
}

#[derive(Clone, Debug)]
struct SearchResult {
    section: &'static str,
    title: String,
    detail: String,
    action: SearchAction,
}

impl From<AudioMetadata> for TrackDisplayMetadata {
    fn from(metadata: AudioMetadata) -> Self {
        Self {
            title: metadata.title,
            artist: metadata.artist,
            album: metadata.album,
            duration: Duration::try_from_secs_f64(metadata.duration_seconds)
                .ok()
                .filter(|duration| !duration.is_zero()),
        }
    }
}

fn load_track_metadata(path: &Path) -> io::Result<LoadedTrackMetadata> {
    let metadata = read_audio_metadata(path)?;
    let (cover_thumbnail, cover_error) = match metadata.cover_art.as_deref() {
        Some(bytes) => match decode_cover_art_thumbnail(bytes) {
            Ok(thumbnail) => (Some(thumbnail), None),
            Err(error) => (None, Some(error.to_string())),
        },
        None => (None, None),
    };

    Ok(LoadedTrackMetadata {
        display: TrackDisplayMetadata::from(metadata),
        cover_thumbnail,
        cover_error,
    })
}

struct TrackMetadataLoader {
    requests: mpsc::Sender<TrackMetadataRequest>,
    events: Receiver<TrackMetadataEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl TrackMetadataLoader {
    fn new() -> io::Result<Self> {
        let (request_sender, request_receiver) = mpsc::channel();
        let (event_sender, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker = thread::Builder::new()
            .name("solarsound-track-metadata".to_owned())
            .spawn(move || {
                while let Ok(request) = request_receiver.recv() {
                    match request {
                        TrackMetadataRequest::Shutdown => break,
                        TrackMetadataRequest::Load(path) => {
                            if worker_cancel.load(Ordering::Acquire) {
                                break;
                            }
                            let result =
                                load_track_metadata(&path).map_err(|error| error.to_string());
                            if worker_cancel.load(Ordering::Acquire)
                                || event_sender
                                    .send(TrackMetadataEvent { path, result })
                                    .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })?;

        Ok(Self {
            requests: request_sender,
            events,
            cancel,
            worker: Some(worker),
        })
    }

    fn request(&self, path: PathBuf) -> io::Result<()> {
        self.requests
            .send(TrackMetadataRequest::Load(path))
            .map_err(|error| io::Error::other(error.to_string()))
    }
}

impl Drop for TrackMetadataLoader {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        let _ = self.requests.send(TrackMetadataRequest::Shutdown);
        if self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err())
        {
            eprintln!("le thread de métadonnées SolarSound s’est terminé anormalement");
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PlaybackOrder {
    Sequential,
    Random,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoopMode {
    Off,
    All,
    One,
}

impl Drop for FolderScan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err())
        {
            eprintln!("le thread d’analyse des dossiers SolarSound s’est terminé anormalement");
        }
    }
}

impl Drop for LibraryIndexScan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err())
        {
            eprintln!(
                "le thread d’indexation de la bibliothèque SolarSound s’est terminé anormalement"
            );
        }
    }
}

const FAVORITES_PLAYLIST_NAME: &str = "Mes coups de coeur";
const MOOD_NAMES: [&str; 6] = ["Triste", "Motivation", "Focus", "Chill", "Soirée", "Flow"];

fn favorites_playlist_index(library: &PlaylistLibrary) -> Option<usize> {
    library
        .playlists
        .iter()
        .position(|playlist| playlist.is_favorites)
        .or_else(|| {
            library
                .playlists
                .iter()
                .position(|playlist| playlist.name == FAVORITES_PLAYLIST_NAME)
        })
}

fn normalized_favorite_path(path: &str) -> io::Result<String> {
    if path.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "le chemin de piste est vide",
        ));
    }

    let absolute = std::path::absolute(path)?;
    let normalized = absolute.to_string_lossy().replace('/', "\\");
    #[cfg(windows)]
    let normalized = normalized.to_lowercase();
    Ok(normalized)
}

fn is_favorite_path(library: &PlaylistLibrary, path: &str) -> io::Result<bool> {
    let Some(index) = favorites_playlist_index(library) else {
        return Ok(false);
    };
    let target = normalized_favorite_path(path)?;
    for track in &library.playlists[index].tracks {
        if !track.path.is_empty() && normalized_favorite_path(&track.path)? == target {
            return Ok(true);
        }
    }
    Ok(false)
}

fn classify_media_file(path: &Path) -> MediaKind {
    let Some(extension) = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return MediaKind::Unsupported;
    };
    if AUDIO_EXTENSIONS.contains(&extension.as_str()) {
        MediaKind::Audio
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        MediaKind::Video
    } else {
        MediaKind::Unsupported
    }
}

fn available_playlist_paths(tracks: &[Track]) -> PlaylistPathAvailability {
    let mut availability = PlaylistPathAvailability {
        paths: Vec::new(),
        missing: 0,
        videos: 0,
        unsupported: 0,
    };
    for track in tracks {
        let path = PathBuf::from(&track.path);
        if !path.is_file() {
            availability.missing += 1;
            continue;
        }
        match classify_media_file(&path) {
            MediaKind::Audio => availability.paths.push(path),
            MediaKind::Video => availability.videos += 1,
            MediaKind::Unsupported => availability.unsupported += 1,
        }
    }
    availability
}

fn read_track_from_audio_file(path: &Path) -> io::Result<Track> {
    if classify_media_file(path) != MediaKind::Audio {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "le fichier n’est pas dans un format audio pris en charge",
        ));
    }
    let path_string = path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "chemin de piste non représentable",
        )
    })?;
    let file_size = std::fs::metadata(path)?.len();
    let metadata = read_audio_metadata(path)?;

    Ok(Track {
        path: path_string.to_owned(),
        title: metadata.title,
        artist: metadata.artist,
        album: metadata.album,
        duration: metadata.duration_seconds,
        bpm: metadata.bpm,
        genre: metadata.genre,
        file_size: Some(file_size),
        ..Default::default()
    })
}

fn playlist_availability_details(availability: &PlaylistPathAvailability) -> String {
    let mut details = Vec::new();
    if availability.missing > 0 {
        details.push(format!("{} fichier(s) absent(s)", availability.missing));
    }
    if availability.videos > 0 {
        details.push(format!("{} vidéo(s) non lue(s)", availability.videos));
    }
    if availability.unsupported > 0 {
        details.push(format!(
            "{} format(s) audio non pris en charge",
            availability.unsupported
        ));
    }
    if details.is_empty() {
        String::new()
    } else {
        format!(" ({})", details.join(", "))
    }
}

fn append_paths_to_queue(queue: &mut Vec<PathBuf>, paths: impl IntoIterator<Item = PathBuf>) {
    queue.extend(paths);
}

fn set_custom_playlist_moods(
    library: &mut PlaylistLibrary,
    playlist_id: &str,
    moods: &[String],
) -> io::Result<()> {
    if let Some(mood) = moods
        .iter()
        .find(|mood| !MOOD_NAMES.contains(&mood.as_str()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("humeur inconnue : {mood}"),
        ));
    }
    let playlist = library
        .playlists
        .iter_mut()
        .find(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    let mut combined: Vec<String> = playlist
        .moods
        .iter()
        .filter(|mood| !MOOD_NAMES.contains(&mood.as_str()))
        .cloned()
        .collect();
    combined.extend(moods.iter().cloned());
    playlist.moods = combined;
    Ok(())
}

fn generate_mood_mix(library: &PlaylistLibrary, mood: &str) -> Vec<Track> {
    if !MOOD_NAMES.contains(&mood) {
        return Vec::new();
    }
    let mut tracks: Vec<Track> = library
        .playlists
        .iter()
        .filter(|playlist| playlist.moods.iter().any(|tag| tag == mood))
        .flat_map(|playlist| playlist.tracks.iter().cloned())
        .collect();
    let mut tracks_without_bpm = Vec::new();
    tracks.retain(|track| {
        if track.bpm.is_some_and(|bpm| bpm > 0.0) {
            true
        } else {
            tracks_without_bpm.push(track.clone());
            false
        }
    });
    let mut ordered = order_flow_tracks(tracks);
    ordered.extend(tracks_without_bpm);
    ordered
}

fn order_flow_tracks(mut tracks: Vec<Track>) -> Vec<Track> {
    if tracks.len() <= 1 {
        return tracks;
    }
    let mut ordered = Vec::with_capacity(tracks.len());
    ordered.push(tracks.remove(0));
    while !tracks.is_empty() {
        let current = ordered.last().expect("a first track was inserted");
        let mut best_index = 0;
        let mut best_score = f64::NEG_INFINITY;
        for (index, candidate) in tracks.iter().enumerate() {
            let score = flow_transition_score(current, candidate);
            if score > best_score {
                best_index = index;
                best_score = score;
            }
        }
        ordered.push(tracks.remove(best_index));
    }
    ordered
}

fn flow_transition_score(first: &Track, second: &Track) -> f64 {
    let mut score = 0.0;
    match (
        first.bpm.filter(|bpm| *bpm > 0.0),
        second.bpm.filter(|bpm| *bpm > 0.0),
    ) {
        (Some(first), Some(second)) => {
            let difference = (first - second).abs();
            score += if difference < 5.0 {
                100.0
            } else if difference < 10.0 {
                80.0
            } else if difference < 20.0 {
                50.0
            } else {
                20.0
            };
        }
        _ => score += 30.0,
    }
    match (first.energy, second.energy) {
        (Some(first), Some(second)) => {
            let difference = (first - second).abs();
            score += if difference < 0.1 {
                50.0
            } else if difference < 0.3 {
                30.0
            } else {
                10.0
            };
        }
        _ => score += 15.0,
    }
    match (first.key.as_deref(), second.key.as_deref()) {
        (Some(first), Some(second)) => {
            let interval = key_interval(first, second);
            score += match interval {
                0 | 7 | 12 => 30.0,
                3 | 4 => 25.0,
                5 => 28.0,
                _ => 5.0,
            };
        }
        _ => score += 10.0,
    }
    match (first.genre.as_deref(), second.genre.as_deref()) {
        (Some(first), Some(second)) if first == second => score += 20.0,
        (Some(_), Some(_)) => score += 5.0,
        _ => score += 8.0,
    }
    score
}

fn key_interval(first: &str, second: &str) -> u8 {
    fn pitch_class(key: &str) -> u8 {
        let mut characters = key.chars();
        let Some(first) = characters.next() else {
            return 0;
        };
        let mut note = first.to_string();
        if let Some(accidental @ ('#' | 'b')) = characters.next() {
            note.push(accidental);
        }
        match note.as_str() {
            "C" => 0,
            "C#" | "Db" => 1,
            "D" => 2,
            "D#" | "Eb" => 3,
            "E" => 4,
            "F" => 5,
            "F#" | "Gb" => 6,
            "G" => 7,
            "G#" | "Ab" => 8,
            "A" => 9,
            "A#" | "Bb" => 10,
            "B" => 11,
            _ => 0,
        }
    }
    (pitch_class(second) + 12 - pitch_class(first)) % 12
}

fn toggle_favorite(library: &mut PlaylistLibrary, track: &Track) -> io::Result<bool> {
    let target = normalized_favorite_path(&track.path)?;
    let index = match favorites_playlist_index(library) {
        Some(index) => index,
        None => {
            let mut id = "favorites".to_owned();
            let mut suffix = 1;
            while library.playlists.iter().any(|playlist| playlist.id == id) {
                id = format!("favorites-{suffix}");
                suffix += 1;
            }
            library.playlists.push(CustomPlaylist {
                id,
                name: FAVORITES_PLAYLIST_NAME.to_owned(),
                is_favorites: true,
                ..Default::default()
            });
            library.playlists.len() - 1
        }
    };
    let playlist = &mut library.playlists[index];
    playlist.is_favorites = true;
    let mut existing_index = None;
    for (track_index, existing) in playlist.tracks.iter().enumerate() {
        if !existing.path.is_empty() && normalized_favorite_path(&existing.path)? == target {
            existing_index = Some(track_index);
            break;
        }
    }
    if let Some(track_index) = existing_index {
        playlist.tracks.remove(track_index);
        Ok(false)
    } else {
        playlist.tracks.push(track.clone());
        Ok(true)
    }
}

fn create_custom_playlist(library: &mut PlaylistLibrary, name: &str) -> io::Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "le nom de la playlist ne peut pas être vide",
        ));
    }

    let mut suffix = 1;
    let id = loop {
        let candidate = format!("rust-playlist-{suffix}");
        if !library
            .playlists
            .iter()
            .any(|playlist| playlist.id == candidate)
        {
            break candidate;
        }
        suffix += 1;
    };
    let order = library
        .playlists
        .iter()
        .filter(|playlist| playlist.folder_id.is_none())
        .count() as i64;
    library.playlists.push(CustomPlaylist {
        id: id.clone(),
        name: name.to_owned(),
        order,
        ..Default::default()
    });
    Ok(id)
}

fn rename_custom_playlist(
    library: &mut PlaylistLibrary,
    playlist_id: &str,
    name: &str,
) -> io::Result<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "le nom de la playlist ne peut pas être vide",
        ));
    }
    let playlist = library
        .playlists
        .iter_mut()
        .find(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    if playlist.is_favorites {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "la playlist de favoris ne peut pas être renommée",
        ));
    }
    playlist.name = name.to_owned();
    Ok(())
}

fn delete_custom_playlist(library: &mut PlaylistLibrary, playlist_id: &str) -> io::Result<()> {
    let index = library
        .playlists
        .iter()
        .position(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    if library.playlists[index].is_favorites {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "la playlist de favoris ne peut pas être supprimée",
        ));
    }
    library.playlists.remove(index);
    Ok(())
}

fn add_paths_to_custom_playlist(
    library: &mut PlaylistLibrary,
    playlist_id: &str,
    paths: &[PathBuf],
) -> io::Result<usize> {
    let index = library
        .playlists
        .iter()
        .position(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    if library.playlists[index].is_favorites {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "les favoris sont gérés depuis le bouton cœur",
        ));
    }

    let mut known_paths = HashSet::new();
    for track in &library.playlists[index].tracks {
        if !track.path.is_empty() {
            known_paths.insert(normalized_favorite_path(&track.path)?);
        }
    }
    let mut tracks_to_add = Vec::new();
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let path_string = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "chemin de piste non représentable",
            )
        })?;
        if !known_paths.insert(normalized_favorite_path(path_string)?) {
            continue;
        }
        tracks_to_add.push(read_track_from_audio_file(path)?);
    }
    let added = tracks_to_add.len();
    library.playlists[index].tracks.extend(tracks_to_add);
    Ok(added)
}

fn remove_custom_playlist_track(
    library: &mut PlaylistLibrary,
    playlist_id: &str,
    track_index: usize,
) -> io::Result<()> {
    let playlist = library
        .playlists
        .iter_mut()
        .find(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    if playlist.is_favorites {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "les favoris sont gérés depuis le bouton cœur",
        ));
    }
    if track_index >= playlist.tracks.len() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "piste introuvable dans la playlist",
        ));
    }
    playlist.tracks.remove(track_index);
    Ok(())
}

fn create_playlist_folder(library: &mut PlaylistLibrary, name: &str) -> io::Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "le nom du dossier ne peut pas être vide",
        ));
    }
    let mut suffix = 1;
    let id = loop {
        let candidate = format!("rust-folder-{suffix}");
        if !library.folders.iter().any(|folder| folder.id == candidate) {
            break candidate;
        }
        suffix += 1;
    };
    let order = library.folders.len() as i64;
    library.folders.push(PlaylistFolder {
        id: id.clone(),
        name: name.to_owned(),
        order,
        ..Default::default()
    });
    Ok(id)
}

fn rename_playlist_folder(
    library: &mut PlaylistLibrary,
    folder_id: &str,
    name: &str,
) -> io::Result<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "le nom du dossier ne peut pas être vide",
        ));
    }
    let folder = library
        .folders
        .iter_mut()
        .find(|folder| folder.id == folder_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "dossier introuvable"))?;
    folder.name = name.to_owned();
    Ok(())
}

fn delete_playlist_folder(library: &mut PlaylistLibrary, folder_id: &str) -> io::Result<()> {
    let index = library
        .folders
        .iter()
        .position(|folder| folder.id == folder_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "dossier introuvable"))?;
    let root_order = library
        .playlists
        .iter()
        .filter(|playlist| playlist.folder_id.is_none())
        .count() as i64;
    let mut moved: Vec<usize> = library
        .playlists
        .iter()
        .enumerate()
        .filter_map(|(index, playlist)| {
            (playlist.folder_id.as_deref() == Some(folder_id)).then_some(index)
        })
        .collect();
    moved.sort_by_key(|&playlist_index| library.playlists[playlist_index].order);
    for (offset, playlist_index) in moved.into_iter().enumerate() {
        let playlist = &mut library.playlists[playlist_index];
        playlist.folder_id = None;
        playlist.order = root_order + offset as i64;
    }
    library.folders.remove(index);
    Ok(())
}

fn move_playlist_to_folder(
    library: &mut PlaylistLibrary,
    playlist_id: &str,
    folder_id: Option<&str>,
) -> io::Result<()> {
    if let Some(folder_id) = folder_id {
        if !library.folders.iter().any(|folder| folder.id == folder_id) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "dossier de destination introuvable",
            ));
        }
    }
    let playlist_index = library
        .playlists
        .iter()
        .position(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    let order = library
        .playlists
        .iter()
        .filter(|playlist| playlist.folder_id.as_deref() == folder_id)
        .count() as i64;
    library.playlists[playlist_index].folder_id = folder_id.map(str::to_owned);
    library.playlists[playlist_index].order = order;
    if let Some(folder_id) = folder_id {
        if let Some(folder) = library
            .folders
            .iter_mut()
            .find(|folder| folder.id == folder_id)
        {
            folder.expanded = true;
        }
    }
    Ok(())
}

fn move_playlist_step(
    library: &mut PlaylistLibrary,
    playlist_id: &str,
    direction: i8,
) -> io::Result<bool> {
    let playlist = library
        .playlists
        .iter()
        .find(|playlist| playlist.id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    let folder_id = playlist.folder_id.clone();
    let mut siblings: Vec<usize> = library
        .playlists
        .iter()
        .enumerate()
        .filter_map(|(index, sibling)| (sibling.folder_id == folder_id).then_some(index))
        .collect();
    siblings.sort_by_key(|&index| library.playlists[index].order);
    let index = siblings
        .iter()
        .position(|&sibling| library.playlists[sibling].id == playlist_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "playlist introuvable"))?;
    let target = index as isize + isize::from(direction);
    if !(0..siblings.len() as isize).contains(&target) {
        return Ok(false);
    }
    siblings.swap(index, target as usize);
    for (order, sibling_index) in siblings.into_iter().enumerate() {
        library.playlists[sibling_index].order = order as i64;
    }
    Ok(true)
}

fn move_playlist_folder_step(
    library: &mut PlaylistLibrary,
    folder_id: &str,
    direction: i8,
) -> io::Result<bool> {
    let mut folders: Vec<usize> = library
        .folders
        .iter()
        .enumerate()
        .map(|(index, _)| index)
        .collect();
    folders.sort_by_key(|&index| library.folders[index].order);
    let index = folders
        .iter()
        .position(|&folder_index| library.folders[folder_index].id == folder_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "dossier introuvable"))?;
    let target = index as isize + isize::from(direction);
    if !(0..folders.len() as isize).contains(&target) {
        return Ok(false);
    }
    folders.swap(index, target as usize);
    for (order, folder_index) in folders.into_iter().enumerate() {
        library.folders[folder_index].order = order as i64;
    }
    Ok(true)
}

fn set_playlist_folder_expanded(
    library: &mut PlaylistLibrary,
    folder_id: &str,
    expanded: bool,
) -> io::Result<bool> {
    let folder = library
        .folders
        .iter_mut()
        .find(|folder| folder.id == folder_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "dossier introuvable"))?;
    if folder.expanded == expanded {
        return Ok(false);
    }
    folder.expanded = expanded;
    Ok(true)
}

struct PlaylistNameEditor {
    playlist_id: Option<String>,
    name: String,
    error: Option<String>,
}

struct FolderNameEditor {
    folder_id: Option<String>,
    name: String,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaylistLoadMode {
    Replace,
    Append,
}

struct PlaylistLoadConfirmation {
    playlist_id: String,
    mode: PlaylistLoadMode,
}

pub struct SolarSoundApp {
    player: PlayerController,
    playlist: Vec<PathBuf>,
    track_metadata_loader: TrackMetadataLoader,
    track_metadata: HashMap<PathBuf, Result<CachedTrackMetadata, String>>,
    pending_track_metadata: HashSet<PathBuf>,
    selected_index: Option<usize>,
    current_index: Option<usize>,
    playback_state: PlaybackState,
    playback_order: PlaybackOrder,
    loop_mode: LoopMode,
    shuffle_order: Vec<usize>,
    shuffle_position: Option<usize>,
    position: Duration,
    duration: Option<Duration>,
    volume: f32,
    error_message: Option<String>,
    persistence_warning: Option<String>,
    persistence: Option<AppPersistence>,
    session: SessionState,
    custom_playlists: PlaylistLibrary,
    selected_custom_playlist_id: Option<String>,
    selected_custom_folder_id: Option<String>,
    playlist_name_editor: Option<PlaylistNameEditor>,
    folder_name_editor: Option<FolderNameEditor>,
    playlist_load_confirmation: Option<PlaylistLoadConfirmation>,
    delete_playlist_confirmation: Option<String>,
    delete_folder_confirmation: Option<String>,
    session_dirty: bool,
    position_owned: bool,
    resume_position_pending: bool,
    last_session_save: Instant,
    folder_scan: Option<FolderScan>,
    folder_scan_feedback: Option<String>,
    library_folders: Vec<PathBuf>,
    selected_library_folder: Option<usize>,
    library_scan: Option<LibraryIndexScan>,
    library_tracks: Vec<Track>,
    library_scan_feedback: Option<String>,
    selected_tab: usize,
    search_text: String,
    queue_filter_text: String,
    search_results_cache_query: String,
    search_results_cache: Vec<SearchResult>,
    search_results_dirty: bool,
    logo: egui::TextureHandle,
    animation_phase: f32,
}

pub struct AppBootstrap {
    persistence: Option<AppPersistence>,
    session: SessionState,
    custom_playlists: PlaylistLibrary,
    persistence_warning: Option<String>,
}

impl AppBootstrap {
    pub fn window_size(&self) -> [f32; 2] {
        [
            self.session.window.width.clamp(900, 7_680) as f32,
            self.session.window.height.clamp(680, 4_320) as f32,
        ]
    }

    pub fn window_position(&self) -> [f32; 2] {
        [self.session.window.x as f32, self.session.window.y as f32]
    }

    pub fn window_maximized(&self) -> bool {
        self.session.window.maximized
    }
}

pub fn load_app_bootstrap() -> AppBootstrap {
    let legacy_dir = std::env::current_exe()
        .ok()
        .and_then(|executable| paths::legacy_python_data_dir(&executable));
    match paths::user_data_dir() {
        Ok(data_dir) => match AppPersistence::load(data_dir, legacy_dir.as_deref()) {
            Ok(loaded) => bootstrap_from_loaded(loaded),
            Err(error) => AppBootstrap {
                persistence: None,
                session: SessionState::default(),
                custom_playlists: PlaylistLibrary::default(),
                persistence_warning: Some(format!(
                    "impossible de charger les données utilisateur de SolarSound : {error}"
                )),
            },
        },
        Err(error) => AppBootstrap {
            persistence: None,
            session: SessionState::default(),
            custom_playlists: PlaylistLibrary::default(),
            persistence_warning: Some(format!(
                "impossible de déterminer le répertoire de données utilisateur : {error}"
            )),
        },
    }
}

fn bootstrap_from_loaded(loaded: LoadedAppState) -> AppBootstrap {
    AppBootstrap {
        persistence: Some(loaded.persistence),
        session: loaded.session,
        custom_playlists: loaded.playlists,
        persistence_warning: if loaded.warnings.is_empty() {
            None
        } else {
            Some(loaded.warnings.join(" · "))
        },
    }
}

fn python_volume_to_gain(value: i64) -> f32 {
    let value = value.clamp(0, 125) as f64;
    if value == 0.0 {
        0.0
    } else if value <= 100.0 {
        let decibels = -60.0 + value * 0.6;
        10.0_f64.powf(decibels / 10.0) as f32
    } else {
        (1.0 + (value - 100.0) * 0.01) as f32
    }
}

fn gain_to_python_volume(gain: f32) -> i64 {
    let gain = if gain.is_finite() {
        f64::from(gain.clamp(0.0, MAX_VOLUME_GAIN))
    } else {
        0.0
    };
    if gain <= 0.0 {
        0
    } else if gain <= 1.0 {
        (((10.0 * gain.log10() + 60.0) / 60.0) * 100.0)
            .round()
            .clamp(0.0, 100.0) as i64
    } else {
        (100.0 + ((gain - 1.0) * 100.0).round()).clamp(100.0, 125.0) as i64
    }
}

fn playback_modes(session: &SessionState) -> (PlaybackOrder, LoopMode) {
    let order = if session.play_mode == "RANDOM" {
        PlaybackOrder::Random
    } else {
        PlaybackOrder::Sequential
    };
    let loop_mode = match session.loop_mode.as_str() {
        "LOOP_ALL" => LoopMode::All,
        "LOOP_ONE" => LoopMode::One,
        _ => LoopMode::Off,
    };
    (order, loop_mode)
}

fn play_mode_value(order: PlaybackOrder, loop_mode: LoopMode) -> &'static str {
    match order {
        PlaybackOrder::Random => "RANDOM",
        PlaybackOrder::Sequential => match loop_mode {
            LoopMode::Off => "SEQUENTIAL",
            LoopMode::All => "LOOP_ALL",
            LoopMode::One => "LOOP_ONE",
        },
    }
}

fn loop_mode_value(loop_mode: LoopMode) -> &'static str {
    match loop_mode {
        LoopMode::Off => "OFF",
        LoopMode::All => "LOOP_ALL",
        LoopMode::One => "LOOP_ONE",
    }
}

fn next_loop_mode(loop_mode: LoopMode) -> LoopMode {
    match loop_mode {
        LoopMode::Off => LoopMode::All,
        LoopMode::All => LoopMode::One,
        LoopMode::One => LoopMode::Off,
    }
}

fn startup_resume_position(
    session: &SessionState,
    has_selected_track: bool,
) -> io::Result<Option<Duration>> {
    if !has_selected_track || !session.resume_position_on_startup {
        return Ok(None);
    }
    if !session.player_position.is_finite() || session.player_position < 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "position de reprise invalide : valeur négative ou non finie",
        ));
    }
    if session.player_position == 0.0 {
        return Ok(None);
    }
    Duration::try_from_secs_f64(session.player_position)
        .map(Some)
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("position de reprise invalide : {error}"),
            )
        })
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
    pub fn new(context: &eframe::CreationContext<'_>, bootstrap: AppBootstrap) -> io::Result<Self> {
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

        let (playback_order, loop_mode) = playback_modes(&bootstrap.session);
        let player = PlayerController::new()?;
        let track_metadata_loader = TrackMetadataLoader::new()?;
        let volume = python_volume_to_gain(bootstrap.session.volume);
        let playlist: Vec<PathBuf> = bootstrap
            .session
            .playlist_tracks
            .iter()
            .map(PathBuf::from)
            .collect();
        let selected_index = usize::try_from(bootstrap.session.current_index)
            .ok()
            .filter(|index| *index < playlist.len());
        let mut error_message = None;
        let (position, resume_position_pending) =
            match startup_resume_position(&bootstrap.session, selected_index.is_some()) {
                Ok(Some(position)) => (position, true),
                Ok(None) => (Duration::ZERO, false),
                Err(error) => {
                    error_message = Some(format!(
                        "impossible de restaurer la position audio : {error}"
                    ));
                    (Duration::ZERO, false)
                }
            };
        if let Err(error) = player.set_volume(volume) {
            error_message = Some(format!("impossible de restaurer le volume : {error}"));
        }
        let selected_tab = bootstrap
            .session
            .current_tab
            .clamp(0, (TABS.len() - 1) as i64) as usize;
        let library_folders = bootstrap
            .session
            .library_folders
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let session = bootstrap.session;

        let mut app = Self {
            player,
            playlist,
            track_metadata_loader,
            track_metadata: HashMap::new(),
            pending_track_metadata: HashSet::new(),
            selected_index,
            current_index: None,
            playback_state: PlaybackState::Stopped,
            playback_order,
            loop_mode,
            shuffle_order: Vec::new(),
            shuffle_position: None,
            position,
            duration: None,
            volume,
            error_message,
            persistence_warning: bootstrap.persistence_warning,
            persistence: bootstrap.persistence,
            session,
            custom_playlists: bootstrap.custom_playlists,
            selected_custom_playlist_id: None,
            selected_custom_folder_id: None,
            playlist_name_editor: None,
            folder_name_editor: None,
            playlist_load_confirmation: None,
            delete_playlist_confirmation: None,
            delete_folder_confirmation: None,
            session_dirty: false,
            position_owned: false,
            resume_position_pending,
            last_session_save: Instant::now(),
            folder_scan: None,
            folder_scan_feedback: None,
            library_folders,
            selected_library_folder: None,
            library_scan: None,
            library_tracks: Vec::new(),
            library_scan_feedback: None,
            selected_tab,
            search_text: String::new(),
            queue_filter_text: String::new(),
            search_results_cache_query: String::new(),
            search_results_cache: Vec::new(),
            search_results_dirty: true,
            logo,
            animation_phase: 0.0,
        };
        app.request_track_metadata(app.playlist.clone());
        if app.playback_order == PlaybackOrder::Random {
            app.rebuild_shuffle_order(app.current_index.or(app.selected_index));
        }
        if !app.library_folders.is_empty() {
            app.start_library_index_scan();
        }
        Ok(app)
    }

    fn mark_session_dirty(&mut self) {
        self.session_dirty = true;
    }

    fn invalidate_search_results(&mut self) {
        self.search_results_dirty = true;
    }

    fn current_track_is_favorite(&mut self) -> bool {
        let Some(path) = self
            .current_index
            .and_then(|index| self.playlist.get(index))
        else {
            return false;
        };
        let Some(path) = path.to_str() else {
            self.error_message =
                Some("impossible de vérifier le favori : chemin non représentable".to_owned());
            return false;
        };
        match is_favorite_path(&self.custom_playlists, path) {
            Ok(is_favorite) => is_favorite,
            Err(error) => {
                self.error_message = Some(format!("impossible de vérifier le favori : {error}"));
                false
            }
        }
    }

    fn save_custom_playlists(&mut self, updated: PlaylistLibrary) -> bool {
        let Some(persistence) = self.persistence.as_ref() else {
            self.error_message =
                Some("impossible d’enregistrer les playlists : stockage indisponible".to_owned());
            return false;
        };
        match persistence.save_playlists(&updated) {
            Ok(()) => {
                self.custom_playlists = updated;
                self.error_message = None;
                self.invalidate_search_results();
                true
            }
            Err(error) => {
                self.error_message =
                    Some(format!("impossible d’enregistrer les playlists : {error}"));
                false
            }
        }
    }

    fn export_custom_playlists(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Fichiers JSON", &["json"])
            .set_file_name("solarsound_playlists_backup.json")
            .save_file()
        else {
            return;
        };
        match save_playlists(&path, &self.custom_playlists) {
            Ok(()) => {
                self.error_message = None;
                self.folder_scan_feedback = Some(format!(
                    "Sauvegarde des playlists créée : {}",
                    path.display()
                ));
            }
            Err(error) => {
                self.error_message =
                    Some(format!("impossible de sauvegarder les playlists : {error}"));
            }
        }
    }

    fn open_playlist_name_editor(&mut self, playlist_id: Option<&str>) {
        let playlist = match playlist_id {
            Some(id) => match self
                .custom_playlists
                .playlists
                .iter()
                .find(|playlist| playlist.id == id)
            {
                Some(playlist) => Some(playlist),
                None => {
                    self.error_message = Some("playlist introuvable".to_owned());
                    return;
                }
            },
            None => None,
        };
        if playlist.is_some_and(|playlist| playlist.is_favorites) {
            return;
        }
        self.playlist_name_editor = Some(PlaylistNameEditor {
            playlist_id: playlist.map(|playlist| playlist.id.clone()),
            name: playlist.map_or_else(String::new, |playlist| playlist.name.clone()),
            error: None,
        });
    }

    fn submit_playlist_name_editor(&mut self) {
        let Some(mut editor) = self.playlist_name_editor.take() else {
            return;
        };
        let mut updated = self.custom_playlists.clone();
        let result = if let Some(playlist_id) = &editor.playlist_id {
            rename_custom_playlist(&mut updated, playlist_id, &editor.name)
                .map(|()| playlist_id.clone())
        } else {
            create_custom_playlist(&mut updated, &editor.name)
        };
        match result {
            Ok(playlist_id) => {
                if self.save_custom_playlists(updated) {
                    self.selected_custom_playlist_id = Some(playlist_id);
                    self.folder_scan_feedback = Some(if editor.playlist_id.is_some() {
                        "Playlist renommée".to_owned()
                    } else {
                        "Playlist créée".to_owned()
                    });
                } else {
                    editor.error =
                        Some("La modification n’a pas été enregistrée ; réessayez.".to_owned());
                    self.playlist_name_editor = Some(editor);
                }
            }
            Err(error) => {
                editor.error = Some(error.to_string());
                self.playlist_name_editor = Some(editor);
            }
        }
    }

    fn open_folder_name_editor(&mut self, folder_id: Option<&str>) {
        let folder = match folder_id {
            Some(id) => match self
                .custom_playlists
                .folders
                .iter()
                .find(|folder| folder.id == id)
            {
                Some(folder) => Some(folder),
                None => {
                    self.error_message = Some("dossier introuvable".to_owned());
                    return;
                }
            },
            None => None,
        };
        self.folder_name_editor = Some(FolderNameEditor {
            folder_id: folder.map(|folder| folder.id.clone()),
            name: folder.map_or_else(String::new, |folder| folder.name.clone()),
            error: None,
        });
    }

    fn submit_folder_name_editor(&mut self) {
        let Some(mut editor) = self.folder_name_editor.take() else {
            return;
        };
        let mut updated = self.custom_playlists.clone();
        let result = if let Some(folder_id) = &editor.folder_id {
            rename_playlist_folder(&mut updated, folder_id, &editor.name)
                .map(|()| folder_id.clone())
        } else {
            create_playlist_folder(&mut updated, &editor.name)
        };
        match result {
            Ok(folder_id) => {
                if self.save_custom_playlists(updated) {
                    self.selected_custom_folder_id = Some(folder_id);
                    self.selected_custom_playlist_id = None;
                    self.folder_scan_feedback = Some(if editor.folder_id.is_some() {
                        "Dossier renommé".to_owned()
                    } else {
                        "Dossier créé".to_owned()
                    });
                } else {
                    editor.error =
                        Some("La modification n’a pas été enregistrée ; réessayez.".to_owned());
                    self.folder_name_editor = Some(editor);
                }
            }
            Err(error) => {
                editor.error = Some(error.to_string());
                self.folder_name_editor = Some(editor);
            }
        }
    }

    fn move_playlist_to_folder(&mut self, playlist_id: &str, folder_id: Option<&str>) {
        let mut updated = self.custom_playlists.clone();
        match move_playlist_to_folder(&mut updated, playlist_id, folder_id) {
            Ok(()) => {
                if self.save_custom_playlists(updated) {
                    self.folder_scan_feedback = Some("Playlist déplacée".to_owned());
                }
            }
            Err(error) => {
                self.error_message = Some(format!("impossible de déplacer la playlist : {error}"));
            }
        }
    }

    fn reorder_custom_playlist(&mut self, playlist_id: &str, direction: i8) {
        let mut updated = self.custom_playlists.clone();
        match move_playlist_step(&mut updated, playlist_id, direction) {
            Ok(true) => {
                self.save_custom_playlists(updated);
            }
            Ok(false) => {}
            Err(error) => {
                self.error_message =
                    Some(format!("impossible de réordonner la playlist : {error}"));
            }
        }
    }

    fn reorder_custom_folder(&mut self, folder_id: &str, direction: i8) {
        let mut updated = self.custom_playlists.clone();
        match move_playlist_folder_step(&mut updated, folder_id, direction) {
            Ok(true) => {
                self.save_custom_playlists(updated);
            }
            Ok(false) => {}
            Err(error) => {
                self.error_message = Some(format!("impossible de réordonner le dossier : {error}"));
            }
        }
    }

    fn toggle_custom_folder(&mut self, folder_id: &str, expanded: bool) {
        let mut updated = self.custom_playlists.clone();
        match set_playlist_folder_expanded(&mut updated, folder_id, expanded) {
            Ok(true) => {
                self.save_custom_playlists(updated);
            }
            Ok(false) => {}
            Err(error) => {
                self.error_message = Some(format!("impossible de modifier le dossier : {error}"));
            }
        }
    }

    fn delete_selected_custom_folder(&mut self) {
        let Some(folder_id) = self.delete_folder_confirmation.take() else {
            return;
        };
        let mut updated = self.custom_playlists.clone();
        match delete_playlist_folder(&mut updated, &folder_id) {
            Ok(()) => {
                if self.save_custom_playlists(updated) {
                    if self.selected_custom_folder_id.as_deref() == Some(&folder_id) {
                        self.selected_custom_folder_id = None;
                    }
                    self.folder_scan_feedback = Some(
                        "Dossier supprimé ; ses playlists ont été déplacées à la racine".to_owned(),
                    );
                } else {
                    self.delete_folder_confirmation = Some(folder_id);
                }
            }
            Err(error) => {
                self.error_message = Some(format!("impossible de supprimer le dossier : {error}"));
            }
        }
    }

    fn add_queue_to_custom_playlist(&mut self, playlist_id: &str) {
        let mut updated = self.custom_playlists.clone();
        match add_paths_to_custom_playlist(&mut updated, playlist_id, &self.playlist) {
            Ok(0) => {
                self.folder_scan_feedback =
                    Some("Aucune nouvelle piste disponible à ajouter".to_owned());
            }
            Ok(count) => {
                if self.save_custom_playlists(updated) {
                    self.folder_scan_feedback =
                        Some(format!("{count} piste(s) ajoutée(s) à la playlist"));
                }
            }
            Err(error) => {
                self.error_message = Some(format!("impossible d’ajouter les pistes : {error}"));
            }
        }
    }

    fn remove_track_from_custom_playlist(&mut self, playlist_id: &str, track_index: usize) {
        let mut updated = self.custom_playlists.clone();
        match remove_custom_playlist_track(&mut updated, playlist_id, track_index) {
            Ok(()) => {
                if self.save_custom_playlists(updated) {
                    self.folder_scan_feedback = Some("Piste retirée de la playlist".to_owned());
                }
            }
            Err(error) => {
                self.error_message = Some(format!("impossible de retirer la piste : {error}"));
            }
        }
    }

    fn set_playlist_moods(&mut self, playlist_id: &str, moods: &[String]) {
        let mut updated = self.custom_playlists.clone();
        match set_custom_playlist_moods(&mut updated, playlist_id, moods) {
            Ok(()) => {
                if self.save_custom_playlists(updated) {
                    self.folder_scan_feedback = Some("Humeurs enregistrées".to_owned());
                }
            }
            Err(error) => {
                self.error_message =
                    Some(format!("impossible d’enregistrer les humeurs : {error}"));
            }
        }
    }

    fn delete_selected_custom_playlist(&mut self) {
        let Some(playlist_id) = self.delete_playlist_confirmation.take() else {
            return;
        };
        let mut updated = self.custom_playlists.clone();
        match delete_custom_playlist(&mut updated, &playlist_id) {
            Ok(()) => {
                if self.save_custom_playlists(updated) {
                    if self.selected_custom_playlist_id.as_deref() == Some(&playlist_id) {
                        self.selected_custom_playlist_id = None;
                    }
                    self.folder_scan_feedback = Some("Playlist supprimée".to_owned());
                } else {
                    self.delete_playlist_confirmation = Some(playlist_id);
                }
            }
            Err(error) => {
                self.error_message = Some(format!("impossible de supprimer la playlist : {error}"));
            }
        }
    }

    fn load_custom_playlist(&mut self, playlist_id: &str) {
        self.load_custom_playlist_with_mode(playlist_id, PlaylistLoadMode::Replace);
    }

    fn load_custom_playlist_with_mode(&mut self, playlist_id: &str, mode: PlaylistLoadMode) {
        let Some(playlist) = self
            .custom_playlists
            .playlists
            .iter()
            .find(|playlist| playlist.id == playlist_id)
        else {
            self.error_message = Some("playlist introuvable".to_owned());
            return;
        };
        let playlist_name = playlist.name.clone();
        let tracks = playlist.tracks.clone();
        match mode {
            PlaylistLoadMode::Replace => {
                self.play_track_collection(&tracks, &format!("Playlist « {playlist_name} »"));
            }
            PlaylistLoadMode::Append => {
                let availability = available_playlist_paths(&tracks);
                let details = playlist_availability_details(&availability);
                if availability.paths.is_empty() {
                    self.folder_scan_feedback = Some(format!(
                        "Aucune piste audio disponible dans « {playlist_name} »{}",
                        details
                    ));
                    return;
                }
                let loaded_count = availability.paths.len();
                self.add_files(availability.paths);
                self.selected_tab = 0;
                self.folder_scan_feedback = Some(format!(
                    "Playlist « {playlist_name} » ajoutée à la file — {loaded_count} piste(s){details}"
                ));
            }
        }
    }

    fn play_mood_mix(&mut self, mood: &str) {
        let tracks = generate_mood_mix(&self.custom_playlists, mood);
        if tracks.is_empty() {
            self.folder_scan_feedback = Some(format!(
                "Aucune piste trouvée pour l’humeur « {mood} » ; attribuez cette humeur à une playlist."
            ));
            return;
        }
        self.play_track_collection(&tracks, &format!("Mix « {mood} » généré"));
    }

    fn play_track_collection(&mut self, tracks: &[Track], label: &str) {
        let availability = available_playlist_paths(tracks);
        let details = playlist_availability_details(&availability);
        if availability.paths.is_empty() {
            self.folder_scan_feedback = Some(format!(
                "Aucune piste audio disponible dans « {label} »{}",
                details
            ));
            return;
        }

        let loaded_count = availability.paths.len();
        self.track_metadata.clear();
        self.playlist = availability.paths;
        self.invalidate_search_results();
        self.request_track_metadata(self.playlist.clone());
        self.selected_index = None;
        self.current_index = None;
        self.reset_persisted_position();
        let first_index = if self.playback_order == PlaybackOrder::Random {
            self.rebuild_shuffle_order(None);
            self.shuffle_order.first().copied().unwrap_or(0)
        } else {
            self.shuffle_order.clear();
            self.shuffle_position = None;
            0
        };
        self.selected_tab = 0;
        self.mark_session_dirty();
        self.play_index(first_index);
        self.folder_scan_feedback = Some(format!(
            "{label} — {loaded_count} piste(s) en lecture{details}"
        ));
    }

    fn toggle_current_track_favorite(&mut self) {
        let Some(path) = self
            .current_index
            .and_then(|index| self.playlist.get(index))
            .cloned()
        else {
            return;
        };
        let Some(path_string) = path.to_str() else {
            self.error_message =
                Some("impossible d’enregistrer le favori : chemin non représentable".to_owned());
            return;
        };
        let is_favorite = match is_favorite_path(&self.custom_playlists, path_string) {
            Ok(is_favorite) => is_favorite,
            Err(error) => {
                self.error_message = Some(format!("impossible de vérifier le favori : {error}"));
                return;
            }
        };
        let track = if is_favorite {
            Track {
                path: path_string.to_owned(),
                title: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                ..Default::default()
            }
        } else {
            match read_track_from_audio_file(&path) {
                Ok(track) => track,
                Err(error) => {
                    self.error_message = Some(format!(
                        "impossible de lire les métadonnées de la piste : {error}"
                    ));
                    return;
                }
            }
        };
        let mut updated = self.custom_playlists.clone();
        match toggle_favorite(&mut updated, &track) {
            Ok(is_favorite) => {
                if self.save_custom_playlists(updated) {
                    self.folder_scan_feedback = Some(if is_favorite {
                        "Piste ajoutée aux coups de coeur".to_owned()
                    } else {
                        "Piste retirée des coups de coeur".to_owned()
                    });
                }
            }
            Err(error) => {
                self.error_message = Some(format!("impossible de modifier le favori : {error}"));
            }
        }
    }

    fn play_favorites(&mut self) {
        let Some(index) = favorites_playlist_index(&self.custom_playlists) else {
            return;
        };
        let playlist_id = self.custom_playlists.playlists[index].id.clone();
        self.load_custom_playlist(&playlist_id);
    }

    fn reset_persisted_position(&mut self) {
        self.position = Duration::ZERO;
        self.session.player_position = 0.0;
        self.position_owned = true;
        self.resume_position_pending = false;
    }

    fn update_session_snapshot(&mut self) -> io::Result<()> {
        self.session.playlist_tracks = self
            .playlist
            .iter()
            .map(|path| {
                path.to_str().map(str::to_owned).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "le chemin {} ne peut pas être représenté dans le format de session",
                            path.display()
                        ),
                    )
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        self.session.library_folders = self
            .library_folders
            .iter()
            .map(|path| {
                path.to_str().map(str::to_owned).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "le chemin de bibliothèque {} ne peut pas être représenté dans le format de session",
                            path.display()
                        ),
                    )
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        self.session.current_index = self
            .current_index
            .or(self.selected_index)
            .map(i64::try_from)
            .transpose()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
            .unwrap_or(0);
        self.session.current_tab = self.selected_tab as i64;
        self.session.volume = gain_to_python_volume(self.volume);
        self.session.play_mode = play_mode_value(self.playback_order, self.loop_mode).to_owned();
        self.session.loop_mode = loop_mode_value(self.loop_mode).to_owned();
        if self.position_owned {
            self.session.player_position = self.position.as_secs_f64();
        }
        Ok(())
    }

    fn save_session_if_needed(&mut self, force: bool) {
        if !self.session_dirty {
            return;
        }
        let interval =
            Duration::from_secs(self.session.position_save_interval_seconds.clamp(1, 30));
        if !force && self.last_session_save.elapsed() < interval {
            return;
        }
        if self.persistence.is_none() {
            self.last_session_save = Instant::now();
            self.record_persistence_warning(
                "la session n’a pas été sauvegardée : stockage utilisateur indisponible".to_owned(),
            );
            return;
        }
        if let Err(error) = self.update_session_snapshot() {
            self.last_session_save = Instant::now();
            self.record_persistence_warning(format!(
                "impossible de préparer la sauvegarde de la session : {error}"
            ));
            return;
        }
        let save_result = self
            .persistence
            .as_ref()
            .map(|persistence| persistence.save_session(&self.session));
        match save_result {
            Some(Ok(())) => {
                self.session_dirty = false;
                self.last_session_save = Instant::now();
            }
            Some(Err(error)) => {
                self.last_session_save = Instant::now();
                self.record_persistence_warning(format!(
                    "impossible de sauvegarder la session : {error}"
                ));
            }
            None => {
                self.last_session_save = Instant::now();
                self.record_persistence_warning(
                    "la session n’a pas été sauvegardée : stockage utilisateur indisponible"
                        .to_owned(),
                );
            }
        }
    }

    fn record_persistence_warning(&mut self, warning: String) {
        match &mut self.persistence_warning {
            Some(existing) if !existing.contains(&warning) => {
                existing.push_str(" · ");
                existing.push_str(&warning);
            }
            Some(_) => {}
            None => self.persistence_warning = Some(warning),
        }
    }

    fn capture_window_state(&mut self, context: &egui::Context) {
        let (inner_rect, outer_rect, maximized) = context.input(|input| {
            let viewport = input.viewport();
            (viewport.inner_rect, viewport.outer_rect, viewport.maximized)
        });
        let mut changed = false;
        let is_maximized = maximized.unwrap_or(self.session.window.maximized);
        if !is_maximized {
            if let Some(rect) = inner_rect {
                let width = rect.width().round().clamp(900.0, 7_680.0) as u32;
                let height = rect.height().round().clamp(680.0, 4_320.0) as u32;
                changed |=
                    self.session.window.width != width || self.session.window.height != height;
                self.session.window.width = width;
                self.session.window.height = height;
            }
            if let Some(rect) = outer_rect {
                let x = rect.left().round() as i64;
                let y = rect.top().round() as i64;
                changed |= self.session.window.x != x || self.session.window.y != y;
                self.session.window.x = x;
                self.session.window.y = y;
            }
        }
        if let Some(maximized) = maximized {
            changed |= self.session.window.maximized != maximized;
            self.session.window.maximized = maximized;
        }
        if changed {
            self.mark_session_dirty();
        }
    }

    fn receive_player_events(&mut self) {
        loop {
            match self.player.try_recv_event() {
                Ok(PlayerEvent::StateChanged(state)) => {
                    if state == PlaybackState::Finished
                        && self.playback_state != PlaybackState::Playing
                    {
                        continue;
                    }
                    self.playback_state = state;
                    if state == PlaybackState::Stopped {
                        self.position = Duration::ZERO;
                        if self.current_index.is_some() {
                            self.position_owned = true;
                            self.session.player_position = 0.0;
                            self.mark_session_dirty();
                        }
                    } else if state == PlaybackState::Finished {
                        if let Some(duration) = self.duration {
                            self.position = duration;
                        }
                        if self.current_index.is_some() {
                            self.position_owned = true;
                            self.session.player_position = self.position.as_secs_f64();
                            self.mark_session_dirty();
                        }
                        if let Some(next_index) = self.next_index() {
                            self.play_index(next_index);
                        }
                    }
                }
                Ok(PlayerEvent::Position(position)) => {
                    self.position = self
                        .duration
                        .map_or(position, |duration| position.min(duration));
                    let interval = self.session.position_save_interval_seconds.clamp(1, 30);
                    let previous_bucket = (self.session.player_position.max(0.0) as u64) / interval;
                    if position.as_secs() / interval != previous_bucket {
                        self.position_owned = true;
                        self.mark_session_dirty();
                    }
                }
                Ok(PlayerEvent::Duration(duration)) => self.duration = duration,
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
        self.folder_scan_feedback = None;
        self.error_message = None;
        let first_new_index = self.playlist.len();
        append_paths_to_queue(&mut self.playlist, paths);
        if self.selected_index.is_none() && self.playlist.len() > first_new_index {
            self.selected_index = Some(first_new_index);
            if self.current_index.is_none() {
                self.reset_persisted_position();
            }
        }
        let tracks_added = self.playlist.len() > first_new_index;
        if tracks_added {
            self.invalidate_search_results();
            self.request_track_metadata(self.playlist[first_new_index..].to_vec());
            self.mark_session_dirty();
            if self.playback_order == PlaybackOrder::Random {
                self.rebuild_shuffle_order(self.current_index.or(self.selected_index));
            }
        }
    }

    fn request_track_metadata(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if !is_audio_file(&path)
                || self.track_metadata.contains_key(&path)
                || !self.pending_track_metadata.insert(path.clone())
            {
                continue;
            }
            if let Err(error) = self.track_metadata_loader.request(path.clone()) {
                self.pending_track_metadata.remove(&path);
                self.track_metadata.insert(path, Err(error.to_string()));
            }
        }
    }

    fn poll_track_metadata(&mut self, context: &egui::Context) {
        loop {
            match self.track_metadata_loader.events.try_recv() {
                Ok(event) => {
                    self.pending_track_metadata.remove(&event.path);
                    if !self.playlist.contains(&event.path) {
                        continue;
                    }
                    let texture_name = format!("track-cover-{}", event.path.display());
                    let result = event.result.map(|loaded| {
                        let cover = loaded.cover_thumbnail.map(|thumbnail| {
                            context.load_texture(
                                texture_name,
                                egui::ColorImage::from_rgba_unmultiplied(
                                    thumbnail.size,
                                    &thumbnail.rgba,
                                ),
                                egui::TextureOptions::LINEAR,
                            )
                        });
                        CachedTrackMetadata {
                            display: loaded.display,
                            cover,
                            cover_error: loaded.cover_error,
                        }
                    });
                    self.track_metadata.insert(event.path, result);
                    self.invalidate_search_results();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.error_message =
                        Some("le thread de métadonnées audio ne répond plus".to_owned());
                    break;
                }
            }
        }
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
        if self.folder_scan.is_some() {
            return;
        }
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.start_folder_scan(folder);
        }
    }

    fn start_folder_scan(&mut self, folder: PathBuf) {
        self.error_message = None;
        self.folder_scan_feedback = None;
        let scan = match spawn_folder_scan(folder) {
            Ok(scan) => scan,
            Err(error) => {
                self.error_message = Some(format!(
                    "impossible de démarrer l’analyse du dossier : {error}"
                ));
                return;
            }
        };
        self.folder_scan = Some(scan);
    }

    fn cancel_folder_scan(&mut self) {
        if let Some(scan) = &mut self.folder_scan {
            scan.cancel.store(true, Ordering::Release);
            scan.cancel_requested = true;
        }
    }

    fn poll_folder_scan(&mut self) {
        let result = {
            let Some(scan) = &mut self.folder_scan else {
                return;
            };
            loop {
                match scan.events.try_recv() {
                    Ok(FolderScanEvent::Progress {
                        directories_scanned,
                        files_found,
                    }) => {
                        scan.directories_scanned = directories_scanned;
                        scan.files_found = files_found;
                    }
                    Ok(FolderScanEvent::Finished(result)) => break Some(result),
                    Err(TryRecvError::Empty) => break None,
                    Err(TryRecvError::Disconnected) => {
                        break Some(Err(io::Error::other(
                            "le thread d’analyse des dossiers s’est arrêté sans résultat",
                        )))
                    }
                }
            }
        };

        if let Some(result) = result {
            self.folder_scan = None;
            match result {
                Ok(FolderScanResult::Completed(paths)) => {
                    let count = paths.len();
                    self.add_files(paths);
                    self.folder_scan_feedback = Some(if count == 0 {
                        "Aucun fichier audio trouvé".to_owned()
                    } else {
                        format!(
                            "{count} fichier{} audio ajouté{}",
                            if count == 1 { "" } else { "s" },
                            if count == 1 { "" } else { "s" }
                        )
                    });
                }
                Ok(FolderScanResult::Cancelled) => {
                    self.folder_scan_feedback = Some("Analyse annulée".to_owned());
                }
                Err(error) => {
                    self.folder_scan_feedback = None;
                    self.error_message = Some(format!("impossible de lire le dossier : {error}"));
                }
            }
        }
    }

    fn add_library_folder(&mut self) {
        if self.library_scan.is_some() {
            return;
        }
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        if self.library_folders.contains(&folder) {
            return;
        }
        self.library_folders.push(folder);
        self.selected_library_folder = Some(self.library_folders.len() - 1);
        self.mark_session_dirty();
        self.start_library_index_scan();
    }

    fn remove_selected_library_folder(&mut self) {
        if self.library_scan.is_some() {
            return;
        }
        let Some(index) = self.selected_library_folder else {
            return;
        };
        if index < self.library_folders.len() {
            self.library_folders.remove(index);
            self.selected_library_folder = None;
            self.mark_session_dirty();
            self.start_library_index_scan();
        }
    }

    fn start_library_index_scan(&mut self) {
        if self.library_scan.is_some() {
            return;
        }
        if self.library_folders.is_empty() {
            self.library_tracks.clear();
            self.invalidate_search_results();
            self.library_scan_feedback = Some("Aucun dossier de bibliothèque configuré".to_owned());
            return;
        }

        self.library_scan_feedback = None;
        match spawn_library_index_scan(self.library_folders.clone()) {
            Ok(scan) => self.library_scan = Some(scan),
            Err(error) => {
                self.library_scan_feedback =
                    Some(format!("Impossible de démarrer l’indexation : {error}"));
            }
        }
    }

    fn cancel_library_index_scan(&mut self) {
        if let Some(scan) = &mut self.library_scan {
            scan.cancel.store(true, Ordering::Release);
            scan.cancel_requested = true;
        }
    }

    fn poll_library_index_scan(&mut self) {
        let result = {
            let Some(scan) = &mut self.library_scan else {
                return;
            };
            loop {
                match scan.events.try_recv() {
                    Ok(LibraryIndexEvent::Progress { message }) => scan.progress = message,
                    Ok(LibraryIndexEvent::Finished(result)) => break Some(result),
                    Err(TryRecvError::Empty) => break None,
                    Err(TryRecvError::Disconnected) => {
                        break Some(Err(io::Error::other(
                            "le thread d’indexation s’est arrêté sans résultat",
                        )))
                    }
                }
            }
        };

        if let Some(result) = result {
            self.library_scan = None;
            match result {
                Ok(LibraryIndexOutcome::Completed(index)) => {
                    self.library_tracks = index.tracks;
                    self.invalidate_search_results();
                    let mut feedback = format!(
                        "Indexation terminée : {} piste(s), {} doublon(s), {} erreur(s).",
                        self.library_tracks.len(),
                        index.duplicate_paths,
                        index.error_count
                    );
                    if !index.error_details.is_empty() {
                        feedback.push_str(" Détails : ");
                        feedback.push_str(&index.error_details.join(" ; "));
                    }
                    self.library_scan_feedback = Some(feedback);
                }
                Ok(LibraryIndexOutcome::Cancelled) => {
                    self.library_scan_feedback =
                        Some("Indexation annulée ; l’index précédent est conservé".to_owned());
                }
                Err(error) => {
                    self.library_scan_feedback = Some(format!(
                        "Échec de l’indexation de la bibliothèque : {error}"
                    ));
                }
            }
        }
    }

    fn play_index(&mut self, index: usize) {
        let Some(path) = self.playlist.get(index).cloned() else {
            return;
        };
        match classify_media_file(&path) {
            MediaKind::Audio => {}
            MediaKind::Video => {
                self.error_message = Some(
                    "vidéo reconnue, mais le lecteur vidéo Rust n’est pas encore disponible"
                        .to_owned(),
                );
                return;
            }
            MediaKind::Unsupported => {
                self.error_message = Some("format audio non pris en charge".to_owned());
                return;
            }
        }
        let start_position = if self.resume_position_pending && self.selected_index == Some(index) {
            self.position
        } else {
            Duration::ZERO
        };
        self.resume_position_pending = false;
        self.selected_index = Some(index);
        self.current_index = Some(index);
        self.set_shuffle_position(index);
        self.playback_state = PlaybackState::Loading;
        self.position = start_position;
        self.session.player_position = start_position.as_secs_f64();
        self.position_owned = true;
        self.duration = None;
        self.mark_session_dirty();
        self.error_message = None;
        if let Err(error) = self.player.play_file_at(path, start_position) {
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
        if self.current_index.is_some() {
            self.reset_persisted_position();
            self.mark_session_dirty();
        }
    }

    fn previous_track(&mut self) {
        if let Some(index) = self.previous_index() {
            self.play_index(index);
        }
    }

    fn next_track(&mut self) {
        if let Some(index) = self.next_index() {
            self.play_index(index);
        }
    }

    fn previous_index(&self) -> Option<usize> {
        previous_playback_index(
            self.current_index,
            self.selected_index,
            self.playlist.len(),
            self.playback_order,
            self.loop_mode,
            &self.shuffle_order,
            self.shuffle_position,
        )
    }

    fn next_index(&self) -> Option<usize> {
        next_playback_index(
            self.current_index,
            self.selected_index,
            self.playlist.len(),
            self.playback_order,
            self.loop_mode,
            &self.shuffle_order,
            self.shuffle_position,
        )
    }

    fn toggle_playback_order(&mut self) {
        self.playback_order = match self.playback_order {
            PlaybackOrder::Sequential => PlaybackOrder::Random,
            PlaybackOrder::Random => PlaybackOrder::Sequential,
        };
        if self.playback_order == PlaybackOrder::Random {
            self.rebuild_shuffle_order(self.current_index.or(self.selected_index));
        } else {
            self.shuffle_order.clear();
            self.shuffle_position = None;
        }
        self.mark_session_dirty();
    }

    fn toggle_loop_mode(&mut self) {
        self.loop_mode = next_loop_mode(self.loop_mode);
        self.mark_session_dirty();
    }

    fn rebuild_shuffle_order(&mut self, anchor: Option<usize>) {
        self.shuffle_order = shuffled_indices(self.playlist.len());
        self.shuffle_position = anchor.and_then(|index| {
            self.shuffle_order
                .iter()
                .position(|&shuffled_index| shuffled_index == index)
        });
    }

    fn set_shuffle_position(&mut self, index: usize) {
        if self.playback_order != PlaybackOrder::Random {
            return;
        }
        if self.shuffle_order.len() != self.playlist.len() || !self.shuffle_order.contains(&index) {
            self.rebuild_shuffle_order(Some(index));
            return;
        }
        self.shuffle_position = self
            .shuffle_order
            .iter()
            .position(|&shuffled_index| shuffled_index == index);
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
        let removed_path = self.playlist.remove(index);
        if !self.playlist.contains(&removed_path) {
            self.track_metadata.remove(&removed_path);
        }
        if self.selected_index.is_none() && !self.playlist.is_empty() {
            self.selected_index = Some(index.min(self.playlist.len() - 1));
        }
        if self.current_index.is_none() {
            self.reset_persisted_position();
        }
        if self.playback_order == PlaybackOrder::Random {
            self.rebuild_shuffle_order(self.current_index.or(self.selected_index));
        }
        self.invalidate_search_results();
        self.mark_session_dirty();
    }

    fn move_queue_track(&mut self, from: usize, to: usize) {
        if !move_item(&mut self.playlist, from, to) {
            return;
        }

        self.selected_index = self
            .selected_index
            .map(|index| moved_index(index, from, to));
        self.current_index = self.current_index.map(|index| moved_index(index, from, to));
        self.shuffle_order = self
            .shuffle_order
            .iter()
            .map(|&index| moved_index(index, from, to))
            .collect();
        self.invalidate_search_results();
        self.mark_session_dirty();
    }

    fn clear_playlist(&mut self) {
        if self.current_index.is_some() {
            self.stop_playback();
        }
        self.playlist.clear();
        self.track_metadata.clear();
        self.selected_index = None;
        self.current_index = None;
        self.shuffle_order.clear();
        self.shuffle_position = None;
        self.reset_persisted_position();
        self.invalidate_search_results();
        self.mark_session_dirty();
    }

    fn display_track_title(&self, path: &Path) -> String {
        self.track_metadata
            .get(path)
            .and_then(|metadata| metadata.as_ref().ok())
            .map(|metadata| metadata.display.title.trim())
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            })
    }

    fn current_title(&self) -> String {
        self.current_index
            .or(self.selected_index)
            .and_then(|index| self.playlist.get(index))
            .map(|path| self.display_track_title(path))
            .unwrap_or_else(|| "Aucun morceau".to_owned())
    }

    fn known_search_tracks(&self) -> Vec<Track> {
        let mut tracks = Vec::new();
        let mut seen_paths = HashSet::new();

        for path in &self.playlist {
            if !is_audio_file(path) {
                continue;
            }
            let path_text = path.to_string_lossy().into_owned();
            if !seen_paths.insert(path_text.clone()) {
                continue;
            }
            let display = self
                .track_metadata
                .get(path)
                .and_then(|result| result.as_ref().ok())
                .map(|metadata| &metadata.display);
            tracks.push(Track {
                path: path_text,
                title: display
                    .map(|metadata| metadata.title.clone())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
                    }),
                artist: display.map_or_else(String::new, |metadata| metadata.artist.clone()),
                album: display.map_or_else(String::new, |metadata| metadata.album.clone()),
                duration: display
                    .and_then(|metadata| metadata.duration)
                    .map_or(0.0, |duration| duration.as_secs_f64()),
                ..Track::default()
            });
        }

        for playlist in &self.custom_playlists.playlists {
            for track in &playlist.tracks {
                if track.path.is_empty() || !seen_paths.insert(track.path.clone()) {
                    continue;
                }
                tracks.push(track.clone());
            }
        }
        for track in &self.library_tracks {
            if track.path.is_empty() || !seen_paths.insert(track.path.clone()) {
                continue;
            }
            tracks.push(track.clone());
        }
        tracks
    }

    fn search_results(&self, query: &str) -> Vec<SearchResult> {
        let tracks = self.known_search_tracks();
        build_search_results(query, &tracks, &self.custom_playlists.playlists, 8)
    }

    fn draw_search_results(&mut self, ctx: &egui::Context, search_rect: egui::Rect) {
        let query = self.search_text.clone();
        if self.search_results_dirty || self.search_results_cache_query != query {
            self.search_results_cache = self.search_results(&query);
            self.search_results_cache_query = query;
            self.search_results_dirty = false;
        }
        if self.search_results_cache.is_empty() {
            return;
        }

        let mut selected_action = None;
        let results = &self.search_results_cache;
        egui::Area::new(egui::Id::new("global-search-results"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(search_rect.left(), search_rect.bottom() + 2.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(300.0);
                    ui.set_max_width(380.0);
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            let mut active_section = None;
                            for result in results {
                                if active_section != Some(result.section) {
                                    if active_section.is_some() {
                                        ui.separator();
                                    }
                                    ui.label(
                                        egui::RichText::new(result.section).strong().color(ACCENT),
                                    );
                                    active_section = Some(result.section);
                                }
                                let label = if result.detail.is_empty() {
                                    result.title.clone()
                                } else {
                                    format!("{}  ·  {}", result.title, result.detail)
                                };
                                if ui.selectable_label(false, label).clicked() {
                                    selected_action = Some(result.action.clone());
                                }
                            }
                        });
                });
            });

        if let Some(action) = selected_action {
            self.activate_search_result(action);
        }
    }

    fn activate_search_result(&mut self, action: SearchAction) {
        match action {
            SearchAction::PlayTrack(track) => {
                let path = PathBuf::from(&track.path);
                if !path.is_file() {
                    self.error_message = Some(format!("fichier introuvable : {}", path.display()));
                    return;
                }
                if classify_media_file(&path) != MediaKind::Audio {
                    self.error_message = Some("format audio non pris en charge".to_owned());
                    return;
                }
                let index = if let Some(index) = self.playlist.iter().position(|item| item == &path)
                {
                    index
                } else {
                    self.add_files([path.clone()]);
                    let Some(index) = self.playlist.iter().position(|item| item == &path) else {
                        self.error_message =
                            Some("impossible d’ajouter la piste trouvée à la file".to_owned());
                        return;
                    };
                    index
                };
                self.selected_tab = 0;
                self.play_index(index);
            }
            SearchAction::PlayCollection { label, tracks } => {
                self.play_track_collection(&tracks, &label);
            }
            SearchAction::OpenPlaylist(id) => {
                if self
                    .custom_playlists
                    .playlists
                    .iter()
                    .any(|playlist| playlist.id == id)
                {
                    self.selected_tab = 2;
                    self.selected_custom_playlist_id = Some(id);
                    self.selected_custom_folder_id = None;
                    self.mark_session_dirty();
                } else {
                    self.error_message = Some("la playlist trouvée n’existe plus".to_owned());
                    return;
                }
            }
        }
        self.search_text.clear();
    }

    fn draw_menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut search_rect = None;
        let mut search_has_focus = false;
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("Fichier", |ui| {
                if ui.button("Ouvrir des fichiers…").clicked() {
                    self.open_file_dialog();
                    ui.close_menu();
                }
                if ui
                    .add_enabled(
                        self.folder_scan.is_none(),
                        egui::Button::new("Ajouter un dossier…"),
                    )
                    .clicked()
                {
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
                let (order_icon, order_bytes, order_label) = match self.playback_order {
                    PlaybackOrder::Sequential => (
                        "aleatoire.svg",
                        include_bytes!("../assets/icons/aleatoire.svg").as_slice(),
                        "Activer la lecture aléatoire",
                    ),
                    PlaybackOrder::Random => (
                        "sequential.svg",
                        include_bytes!("../assets/icons/sequential.svg").as_slice(),
                        "Revenir à la lecture séquentielle",
                    ),
                };
                if icon_text_button(ui, order_icon, order_bytes, order_label, 16.0, true).clicked()
                {
                    self.toggle_playback_order();
                    ui.close_menu();
                }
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
                let response = ui.add_sized(
                    [300.0, 26.0],
                    egui::TextEdit::singleline(&mut self.search_text)
                        .hint_text("Rechercher pistes, albums, artistes, playlists…"),
                );
                search_rect = Some(response.rect);
                search_has_focus = response.has_focus();
                ui.add(svg_image(
                    "loupe.svg",
                    include_bytes!("../assets/icons/loupe.svg"),
                    16.0,
                    ACCENT,
                ));
            });
        });
        if search_has_focus && !self.search_text.trim().is_empty() {
            if let Some(search_rect) = search_rect {
                self.draw_search_results(ui.ctx(), search_rect);
            }
        }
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
        let current_track_path = self
            .current_index
            .or(self.selected_index)
            .and_then(|index| self.playlist.get(index));
        let current_metadata = self
            .current_index
            .or(self.selected_index)
            .and_then(|index| self.playlist.get(index))
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok());
        let current_cover = current_track_path
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok())
            .and_then(|metadata| metadata.cover.clone());
        let current_cover_error = current_track_path
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok())
            .and_then(|metadata| metadata.cover_error.clone());
        let current_artist = current_metadata
            .map(|metadata| metadata.display.artist.clone())
            .filter(|artist| !artist.is_empty())
            .unwrap_or_else(|| "—".to_owned());
        let current_album = current_metadata
            .map(|metadata| {
                let mut details = metadata.display.album.clone();
                if let Some(duration) = metadata.display.duration {
                    if !details.is_empty() {
                        details.push_str(" · ");
                    }
                    details.push_str(&format_duration(duration));
                }
                details
            })
            .unwrap_or_default();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (cover_rect, _) =
                ui.allocate_exact_size(egui::vec2(80.0, 80.0), egui::Sense::hover());
            let cover_response = if let Some(texture) = &current_cover {
                ui.put(
                    cover_rect,
                    egui::Image::from_texture(texture)
                        .fit_to_exact_size(egui::vec2(80.0, 80.0))
                        .maintain_aspect_ratio(true),
                )
            } else {
                ui.put(
                    cover_rect,
                    svg_image(
                        "defaultcover.svg",
                        include_bytes!("../assets/icons/defaultcover.svg"),
                        80.0,
                        TEXT_MUTED,
                    ),
                )
            };
            if let Some(error) = current_cover_error {
                cover_response.on_hover_text(format!("Pochette illisible : {error}"));
            }
            ui.vertical(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(self.current_title())
                        .size(17.0)
                        .strong()
                        .color(ACCENT_BRIGHT),
                );
                ui.label(
                    egui::RichText::new(current_artist)
                        .small()
                        .color(TEXT_SECONDARY),
                );
                ui.label(egui::RichText::new(current_album).small().color(TEXT_MUTED));
            });
            ui.add_space(4.0);
            self.draw_visualizer(ui);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new("VOL").size(10.0).color(TEXT_MUTED));
                let mut volume_setting = gain_to_python_volume(self.volume) as f32;
                if ui
                    .add_sized(
                        [22.0, 60.0],
                        egui::Slider::new(&mut volume_setting, 0.0..=125.0)
                            .step_by(1.0)
                            .vertical()
                            .show_value(false),
                    )
                    .changed()
                {
                    self.volume = python_volume_to_gain(volume_setting.round() as i64);
                    self.mark_session_dirty();
                    if let Err(error) = self.player.set_volume(self.volume) {
                        self.error_message =
                            Some(format!("impossible de régler le volume : {error}"));
                    }
                }
                ui.label(
                    egui::RichText::new(format!("{}%", volume_setting.round() as i64))
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                );
            });
        });
    }

    fn draw_visualizer(&mut self, ui: &mut egui::Ui) {
        let width = (ui.available_width() - 48.0).max(0.0);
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

    fn draw_progress(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format_duration(self.position))
                    .monospace()
                    .size(11.0)
                    .color(TEXT_SECONDARY),
            );
            let bar_width = (ui.available_width() - 62.0).max(30.0);
            let seekable_duration = self.duration.filter(|duration| !duration.is_zero());
            let can_seek = seekable_duration.is_some()
                && matches!(
                    self.playback_state,
                    PlaybackState::Playing | PlaybackState::Paused
                );
            let sense = if can_seek {
                egui::Sense::click_and_drag()
            } else {
                egui::Sense::hover()
            };
            let (rect, response) = ui.allocate_exact_size(egui::vec2(bar_width, 8.0), sense);
            let mut progress = playback_progress(self.position, self.duration);
            let mut seek_target = None;
            if can_seek {
                if let Some(pointer) = response.interact_pointer_pos() {
                    if response.dragged() || response.clicked() || response.drag_stopped() {
                        progress = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                    }
                    if response.clicked() || response.drag_stopped() {
                        if let Some(duration) = seekable_duration {
                            seek_target = Some(Duration::from_secs_f64(
                                duration.as_secs_f64() * f64::from(progress),
                            ));
                        }
                    }
                }
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
            ui.painter().rect_filled(rect, 4.0, BG_SECONDARY);
            if progress > 0.0 {
                let progress_rect = egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(rect.left() + rect.width() * progress, rect.bottom()),
                );
                ui.painter().rect_filled(progress_rect, 4.0, ACCENT);
            }
            ui.label(
                egui::RichText::new(
                    self.duration
                        .map(format_duration)
                        .unwrap_or_else(|| "--:--".to_owned()),
                )
                .monospace()
                .size(11.0)
                .color(TEXT_SECONDARY),
            );
            if let Some(position) = seek_target {
                self.seek_to(position);
            }
        });
    }

    fn seek_to(&mut self, position: Duration) {
        if let Err(error) = self.player.seek(position) {
            self.error_message = Some(format!(
                "impossible d’envoyer la commande de seek : {error}"
            ));
        } else {
            self.position = position;
            self.session.player_position = position.as_secs_f64();
            self.position_owned = true;
            self.resume_position_pending = false;
            self.mark_session_dirty();
        }
    }

    fn draw_transport(&mut self, ui: &mut egui::Ui) {
        let has_current_track = self
            .current_index
            .is_some_and(|index| self.playlist.get(index).is_some());
        let current_is_favorite = self.current_track_is_favorite();
        let next_track = self.next_index().and_then(|index| self.playlist.get(index));
        let next_title = next_track
            .map(|path| self.display_track_title(path))
            .unwrap_or_else(|| "Aucun morceau".to_owned());
        let next_cover = next_track
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok())
            .and_then(|metadata| metadata.cover.clone());
        let next_cover_error = next_track
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok())
            .and_then(|metadata| metadata.cover_error.clone());
        let next_details = next_track
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok())
            .map(|metadata| {
                let display = &metadata.display;
                let mut details = if display.artist.is_empty() {
                    "Artiste inconnu".to_owned()
                } else {
                    display.artist.clone()
                };
                if !display.album.is_empty() {
                    details.push_str(" · ");
                    details.push_str(&display.album);
                }
                if let Some(duration) = display.duration {
                    details.push_str(" · ");
                    details.push_str(&format_duration(duration));
                }
                details
            })
            .unwrap_or_else(|| {
                if next_track.is_some() {
                    "Artiste inconnu".to_owned()
                } else {
                    "—".to_owned()
                }
            });
        ui.columns(3, |columns| {
            let left_column_width = columns[0].available_width();
            columns[0].allocate_ui_with_layout(
                egui::vec2(left_column_width, 62.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.horizontal_centered(|ui| {
                        let (loop_icon, loop_bytes, loop_tooltip) = match self.loop_mode {
                            LoopMode::Off => (
                                "sequential.svg",
                                include_bytes!("../assets/icons/sequential.svg").as_slice(),
                                "Boucle désactivée",
                            ),
                            LoopMode::All => (
                                "boucle.svg",
                                include_bytes!("../assets/icons/boucle.svg").as_slice(),
                                "Boucle sur toute la liste",
                            ),
                            LoopMode::One => (
                                "oneboucle.svg",
                                include_bytes!("../assets/icons/oneboucle.svg").as_slice(),
                                "Boucle sur le morceau actuel",
                            ),
                        };
                        if icon_button(ui, loop_icon, loop_bytes, 18.0, loop_tooltip, true)
                            .clicked()
                        {
                            self.toggle_loop_mode();
                        }

                        let (order_icon, order_bytes, order_tooltip) = match self.playback_order {
                            PlaybackOrder::Sequential => (
                                "sequential.svg",
                                include_bytes!("../assets/icons/sequential.svg").as_slice(),
                                "Activer la lecture aléatoire",
                            ),
                            PlaybackOrder::Random => (
                                "aleatoire.svg",
                                include_bytes!("../assets/icons/aleatoire.svg").as_slice(),
                                "Désactiver la lecture aléatoire",
                            ),
                        };
                        if icon_button(ui, order_icon, order_bytes, 18.0, order_tooltip, true)
                            .clicked()
                        {
                            self.toggle_playback_order();
                        }
                        let favorite_label = if current_is_favorite {
                            "Retirer des coups de coeur"
                        } else {
                            "Ajouter aux coups de coeur"
                        };
                        let favorite_button = ui.add_enabled(
                            has_current_track,
                            egui::Button::image(svg_image(
                                "heart.svg",
                                include_bytes!("../assets/icons/heart.svg"),
                                18.0,
                                if current_is_favorite {
                                    ACCENT_BRIGHT
                                } else {
                                    ACCENT
                                },
                            ))
                            .min_size(egui::vec2(30.0, 30.0)),
                        );
                        if favorite_button.on_hover_text(favorite_label).clicked() {
                            self.toggle_current_track_favorite();
                        }
                    });
                },
            );

            let center_column_width = columns[1].available_width();
            columns[1].allocate_ui_with_layout(
                egui::vec2(center_column_width, 62.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.horizontal_centered(|ui| {
                        if icon_button(
                            ui,
                            "preview.svg",
                            include_bytes!("../assets/icons/preview.svg"),
                            22.0,
                            "Morceau précédent",
                            self.previous_index().is_some(),
                        )
                        .clicked()
                        {
                            self.previous_track();
                        }
                        let (play_filename, play_bytes) =
                            if self.playback_state == PlaybackState::Playing {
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
                                !self.playlist.is_empty()
                                    && self.playback_state != PlaybackState::Loading,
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
                            self.next_index().is_some(),
                        )
                        .clicked()
                        {
                            self.next_track();
                        }
                    });
                },
            );

            let preview_column_width = columns[2].available_width();
            columns[2].allocate_ui_with_layout(
                egui::vec2(preview_column_width, 62.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let preview_width = ui.available_width().min(290.0);
                    let (preview_rect, _) = ui
                        .allocate_exact_size(egui::vec2(preview_width, 62.0), egui::Sense::hover());
                    ui.painter().rect_filled(preview_rect, 6.0, BG_LIST);
                    ui.painter().rect_stroke(
                        preview_rect,
                        6.0,
                        egui::Stroke::new(1.0_f32, BORDER_BRIGHT),
                    );
                    let cover_rect = egui::Rect::from_min_size(
                        preview_rect.min + egui::vec2(8.0, 8.0),
                        egui::vec2(46.0, 46.0),
                    );
                    let cover_response = if let Some(texture) = &next_cover {
                        ui.put(
                            cover_rect,
                            egui::Image::from_texture(texture)
                                .fit_to_exact_size(egui::vec2(46.0, 46.0))
                                .maintain_aspect_ratio(true),
                        )
                    } else {
                        ui.put(
                            cover_rect,
                            svg_image(
                                "defaultcover.svg",
                                include_bytes!("../assets/icons/defaultcover.svg"),
                                46.0,
                                TEXT_MUTED,
                            ),
                        )
                    };
                    if let Some(error) = &next_cover_error {
                        cover_response.on_hover_text(format!("Pochette illisible : {error}"));
                    }
                    let info_left = preview_rect.left() + 62.0;
                    let info_width = preview_rect.right() - info_left - 8.0;
                    let prefix_rect = egui::Rect::from_min_size(
                        egui::pos2(info_left, preview_rect.top() + 5.0),
                        egui::vec2(info_width, 13.0),
                    );
                    ui.put(
                        prefix_rect,
                        egui::Label::new(
                            egui::RichText::new("Prochain :").size(10.0).color(ACCENT),
                        ),
                    );
                    let title_rect = egui::Rect::from_min_size(
                        egui::pos2(info_left, preview_rect.top() + 20.0),
                        egui::vec2(info_width, 18.0),
                    );
                    ui.put(
                        title_rect,
                        egui::Label::new(
                            egui::RichText::new(&next_title)
                                .size(12.0)
                                .strong()
                                .color(TEXT),
                        )
                        .truncate(),
                    )
                    .on_hover_text(next_title);
                    let details_rect = egui::Rect::from_min_size(
                        egui::pos2(info_left, preview_rect.top() + 39.0),
                        egui::vec2(info_width, 14.0),
                    );
                    ui.put(
                        details_rect,
                        egui::Label::new(
                            egui::RichText::new(&next_details)
                                .size(9.0)
                                .color(TEXT_SECONDARY),
                        )
                        .truncate(),
                    )
                    .on_hover_text(next_details);
                },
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
                    self.mark_session_dirty();
                }
            }
        });
        ui.separator();
    }

    fn draw_playlist_tab(&mut self, ui: &mut egui::Ui, hovering_files: bool) {
        let favorites_available = favorites_playlist_index(&self.custom_playlists)
            .is_some_and(|index| !self.custom_playlists.playlists[index].tracks.is_empty());
        let mut selected_mood = None;
        ui.horizontal_wrapped(|ui| {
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
                self.folder_scan.is_none(),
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
            ui.add_sized(
                [190.0, 25.0],
                egui::TextEdit::singleline(&mut self.queue_filter_text)
                    .hint_text("Filtrer la file…"),
            );
        });
        let mut cancel_folder_scan = false;
        if let Some(scan) = &self.folder_scan {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(format!(
                    "Analyse : {} dossier(s), {} fichier(s) audio trouvé(s)",
                    scan.directories_scanned, scan.files_found
                ));
                let cancel_label = if scan.cancel_requested {
                    "Annulation…"
                } else {
                    "Annuler"
                };
                if ui
                    .add_enabled(!scan.cancel_requested, egui::Button::new(cancel_label))
                    .clicked()
                {
                    cancel_folder_scan = true;
                }
            });
        }
        if cancel_folder_scan {
            self.cancel_folder_scan();
        }
        if let Some(feedback) = &self.folder_scan_feedback {
            ui.label(egui::RichText::new(feedback).color(TEXT_SECONDARY));
        }
        ui.horizontal_wrapped(|ui| {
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
                if icon_text_button(ui, icon_name, icon_bytes, mood, 16.0, true).clicked() {
                    selected_mood = Some(mood.to_owned());
                }
            }
            if icon_text_button(
                ui,
                "mesplaylists.svg",
                include_bytes!("../assets/icons/mesplaylists.svg"),
                "Mes Playlists",
                16.0,
                true,
            )
            .clicked()
            {
                self.selected_tab = 2;
                self.mark_session_dirty();
            }
            if icon_text_button(
                ui,
                "heart.svg",
                include_bytes!("../assets/icons/heart.svg"),
                "Coups de coeur",
                16.0,
                favorites_available,
            )
            .clicked()
            {
                self.play_favorites();
            }
        });
        if let Some(mood) = selected_mood {
            self.play_mood_mix(&mood);
        }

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

        let query = self.queue_filter_text.to_lowercase();
        let rows: Vec<(usize, String, Option<String>, Option<String>)> = self
            .playlist
            .iter()
            .enumerate()
            .filter_map(|(index, path)| {
                let filename = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let display_title = if classify_media_file(path) == MediaKind::Video {
                    format!("[Vidéo] {filename}")
                } else {
                    filename.clone()
                };
                if !display_title.to_lowercase().contains(&query) {
                    return None;
                }

                let title = if classify_media_file(path) == MediaKind::Audio {
                    self.display_track_title(path)
                } else {
                    display_title
                };
                let metadata = self.track_metadata.get(path);
                let details = match metadata {
                    Some(Ok(metadata)) => {
                        let mut parts = Vec::new();
                        if !metadata.display.artist.is_empty() {
                            parts.push(metadata.display.artist.clone());
                        }
                        if !metadata.display.album.is_empty() {
                            parts.push(metadata.display.album.clone());
                        }
                        if let Some(duration) = metadata.display.duration {
                            parts.push(format_duration(duration));
                        }
                        (!parts.is_empty()).then(|| parts.join(" · "))
                    }
                    Some(Err(_)) => Some("Métadonnées indisponibles".to_owned()),
                    None if self.pending_track_metadata.contains(path) => {
                        Some("Chargement des métadonnées…".to_owned())
                    }
                    None => None,
                };
                let metadata_error = metadata.and_then(|result| result.as_ref().err()).cloned();
                Some((index, title, details, metadata_error))
            })
            .collect();
        let mut play_request = None;
        let mut remove_request = None;
        let mut reorder_request = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, title, details, metadata_error) in rows {
                    let row =
                        ui.dnd_drag_source(egui::Id::new(("queue-track", index)), index, |ui| {
                            ui.horizontal(|ui| {
                                let active = self.current_index == Some(index)
                                    && matches!(
                                        self.playback_state,
                                        PlaybackState::Playing | PlaybackState::Paused
                                    );
                                ui.label(
                                    egui::RichText::new(if active { "▶" } else { " " })
                                        .color(ACCENT),
                                );
                                ui.vertical(|ui| {
                                    let response = ui
                                        .selectable_label(
                                            self.selected_index == Some(index),
                                            format!("{:02}   {title}", index + 1),
                                        )
                                        .on_hover_text(metadata_error.as_deref().unwrap_or(&title));
                                    if response.clicked() {
                                        if self.current_index.is_none()
                                            && self.selected_index != Some(index)
                                        {
                                            self.reset_persisted_position();
                                        }
                                        self.selected_index = Some(index);
                                        if self.current_index.is_none() {
                                            self.set_shuffle_position(index);
                                        }
                                        self.mark_session_dirty();
                                    }
                                    if response.double_clicked() {
                                        play_request = Some(index);
                                    }
                                    if let Some(details) = &details {
                                        let details_color = if metadata_error.is_some() {
                                            egui::Color32::from_rgb(255, 155, 125)
                                        } else {
                                            TEXT_SECONDARY
                                        };
                                        ui.label(
                                            egui::RichText::new(details)
                                                .small()
                                                .color(details_color),
                                        );
                                    }
                                });
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Retirer de la file")
                                    .clicked()
                                {
                                    remove_request = Some(index);
                                }
                                ui.label(egui::RichText::new("↕").color(TEXT_MUTED))
                                    .on_hover_text("Faire glisser pour réordonner");
                            });
                        });
                    if let Some(from) = row.response.dnd_release_payload::<usize>() {
                        reorder_request = Some((*from, index));
                    }
                    ui.separator();
                }
            });
        if let Some(index) = remove_request {
            self.remove_track(index);
        } else if let Some(index) = play_request {
            self.play_index(index);
        } else if let Some((from, to)) = reorder_request {
            self.move_queue_track(from, to);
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
                    ui.label(
                        "Les vidéos sont reconnues, mais leur import et leur lecture attendent le moteur vidéo.",
                    );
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
        let mut playlist_rows: Vec<(String, String, usize, bool, Option<String>, i64)> = self
            .custom_playlists
            .playlists
            .iter()
            .map(|playlist| {
                (
                    playlist.id.clone(),
                    playlist.name.clone(),
                    playlist.tracks.len(),
                    playlist.is_favorites,
                    playlist.folder_id.clone(),
                    playlist.order,
                )
            })
            .collect();
        playlist_rows.sort_by_key(|playlist| playlist.5);
        let mut folder_rows: Vec<(String, String, bool, i64, usize)> = self
            .custom_playlists
            .folders
            .iter()
            .map(|folder| {
                (
                    folder.id.clone(),
                    folder.name.clone(),
                    folder.expanded,
                    folder.order,
                    self.custom_playlists
                        .playlists
                        .iter()
                        .filter(|playlist| playlist.folder_id.as_deref() == Some(&folder.id))
                        .count(),
                )
            })
            .collect();
        folder_rows.sort_by_key(|folder| folder.3);
        let selected_playlist = self.selected_custom_playlist_id.as_deref().and_then(|id| {
            self.custom_playlists
                .playlists
                .iter()
                .find(|playlist| playlist.id == id)
        });
        let selected_folder = self.selected_custom_folder_id.as_deref().and_then(|id| {
            self.custom_playlists
                .folders
                .iter()
                .find(|folder| folder.id == id)
        });
        let mut selected_id = None;
        let mut selected_folder_id = None;
        let mut create_playlist = false;
        let mut create_folder = false;
        let mut export_playlists = false;
        let mut rename_playlist = None;
        let mut rename_folder = None;
        let mut load_playlist = None;
        let mut add_queue = None;
        let mut remove_track = None;
        let mut update_moods = None;
        let mut request_delete = None;
        let mut request_delete_folder = None;
        let mut toggle_folder = None;
        let mut move_playlist = None;
        let mut reorder_playlist = None;
        let mut reorder_folder = None;

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() * 0.32);
                ui.heading("Mes Playlists");
                ui.separator();
                if icon_text_button(
                    ui,
                    "ajout.svg",
                    include_bytes!("../assets/icons/ajout.svg"),
                    "Nouvelle playlist",
                    16.0,
                    true,
                )
                .clicked()
                {
                    create_playlist = true;
                }
                if icon_text_button(
                    ui,
                    "dossier.svg",
                    include_bytes!("../assets/icons/dossier.svg"),
                    "Nouveau dossier",
                    16.0,
                    true,
                )
                .clicked()
                {
                    create_folder = true;
                }
                if icon_text_button(
                    ui,
                    "sauvegarde.svg",
                    include_bytes!("../assets/icons/sauvegarde.svg"),
                    "Sauvegarder toutes les playlists",
                    16.0,
                    true,
                )
                .clicked()
                {
                    export_playlists = true;
                }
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
                    if icon_button(
                        ui,
                        "editer.svg",
                        include_bytes!("../assets/icons/editer.svg"),
                        16.0,
                        "Modifier",
                        selected_playlist
                            .as_ref()
                            .is_some_and(|playlist| !playlist.is_favorites),
                    )
                    .clicked()
                    {
                        rename_playlist = selected_playlist
                            .as_ref()
                            .map(|playlist| playlist.id.clone());
                    }
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let root_playlists: Vec<_> = playlist_rows
                        .iter()
                        .filter(|playlist| playlist.4.is_none())
                        .collect();
                    if root_playlists.is_empty() && folder_rows.is_empty() {
                        ui.label("Aucune playlist enregistrée");
                    }
                    if !root_playlists.is_empty() {
                        ui.label(egui::RichText::new("À la racine").color(TEXT_SECONDARY));
                        for (id, name, track_count, is_favorites, _, _) in root_playlists {
                            let name = if *is_favorites {
                                format!("{name}  ♥")
                            } else {
                                name.clone()
                            };
                            if ui
                                .selectable_label(
                                    self.selected_custom_playlist_id.as_deref() == Some(id),
                                    format!("{name}  ·  {track_count} morceaux"),
                                )
                                .clicked()
                            {
                                selected_id = Some(id.clone());
                            }
                        }
                    }
                    for (folder_id, folder_name, expanded, _, track_count) in &folder_rows {
                        ui.horizontal(|ui| {
                            if ui.small_button(if *expanded { "▾" } else { "▸" }).clicked() {
                                toggle_folder = Some((folder_id.clone(), !expanded));
                            }
                            if ui
                                .selectable_label(
                                    self.selected_custom_folder_id.as_deref() == Some(folder_id),
                                    format!("{folder_name}  ·  {track_count} playlists"),
                                )
                                .clicked()
                            {
                                selected_folder_id = Some(folder_id.clone());
                            }
                        });
                        if *expanded {
                            for (id, name, track_count, is_favorites, _, _) in
                                playlist_rows.iter().filter(|playlist| {
                                    playlist.4.as_deref() == Some(folder_id.as_str())
                                })
                            {
                                let name = if *is_favorites {
                                    format!("{name}  ♥")
                                } else {
                                    name.clone()
                                };
                                if ui
                                    .selectable_label(
                                        self.selected_custom_playlist_id.as_deref() == Some(id),
                                        format!("  {name}  ·  {track_count} morceaux"),
                                    )
                                    .clicked()
                                {
                                    selected_id = Some(id.clone());
                                }
                            }
                        }
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                if let Some(folder) = &selected_folder {
                    let folder_position = folder_rows
                        .iter()
                        .position(|row| row.0 == folder.id)
                        .unwrap_or(0);
                    let track_count = folder_rows.get(folder_position).map_or(0, |row| row.4);
                    ui.heading(&folder.name);
                    ui.label(format!("{track_count} playlist(s) dans ce dossier"));
                    ui.horizontal(|ui| {
                        if ui.button("Renommer").clicked() {
                            rename_folder = Some(folder.id.clone());
                        }
                        if ui.button("Supprimer").clicked() {
                            request_delete_folder = Some(folder.id.clone());
                        }
                        if ui
                            .add_enabled(folder_position > 0, egui::Button::new("↑"))
                            .clicked()
                        {
                            reorder_folder = Some((folder.id.clone(), -1));
                        }
                        if ui
                            .add_enabled(
                                folder_position + 1 < folder_rows.len(),
                                egui::Button::new("↓"),
                            )
                            .clicked()
                        {
                            reorder_folder = Some((folder.id.clone(), 1));
                        }
                    });
                    ui.label(
                        egui::RichText::new(
                            "Les playlists du dossier restent conservées s’il est supprimé.",
                        )
                        .color(TEXT_SECONDARY),
                    );
                } else if let Some(playlist) = &selected_playlist {
                    ui.heading(&playlist.name);
                    ui.label(format!("{} morceau(x)", playlist.tracks.len()));
                    if playlist.is_favorites {
                        ui.label(
                            egui::RichText::new("Les favoris se gèrent depuis le cœur du lecteur.")
                                .color(TEXT_SECONDARY),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !playlist.tracks.is_empty(),
                                egui::Button::new("Charger la playlist"),
                            )
                            .clicked()
                        {
                            load_playlist = Some(playlist.id.clone());
                        }
                        if ui
                            .add_enabled(
                                !playlist.is_favorites && !self.playlist.is_empty(),
                                egui::Button::new("Ajouter la file"),
                            )
                            .clicked()
                        {
                            add_queue = Some(playlist.id.clone());
                        }
                        if !playlist.is_favorites {
                            if ui.button("Renommer").clicked() {
                                rename_playlist = Some(playlist.id.clone());
                            }
                            if ui.button("Supprimer").clicked() {
                                request_delete = Some(playlist.id.clone());
                            }
                        }
                    });
                    let original_moods: Vec<String> = playlist
                        .moods
                        .iter()
                        .filter(|mood| MOOD_NAMES.contains(&mood.as_str()))
                        .cloned()
                        .collect();
                    let mut moods = original_moods.clone();
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Humeurs :");
                        for mood in MOOD_NAMES {
                            let mut selected = moods.iter().any(|tag| tag == mood);
                            if ui.checkbox(&mut selected, mood).changed() {
                                if selected {
                                    moods.push(mood.to_owned());
                                } else {
                                    moods.retain(|tag| tag != mood);
                                }
                            }
                        }
                    });
                    if moods != original_moods {
                        update_moods = Some((playlist.id.clone(), moods));
                    }
                    let unknown_moods: Vec<_> = playlist
                        .moods
                        .iter()
                        .filter(|mood| !MOOD_NAMES.contains(&mood.as_str()))
                        .collect();
                    if !unknown_moods.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "Autres humeurs conservées : {}",
                                unknown_moods
                                    .iter()
                                    .map(|mood| mood.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ))
                            .color(TEXT_MUTED),
                        );
                    }
                    ui.horizontal(|ui| {
                        let current_folder_name = playlist
                            .folder_id
                            .as_deref()
                            .and_then(|folder_id| {
                                folder_rows.iter().find(|folder| folder.0 == folder_id)
                            })
                            .map_or_else(|| "À la racine".to_owned(), |folder| folder.1.clone());
                        let mut target_folder_id = playlist.folder_id.clone();
                        egui::ComboBox::from_id_salt(("playlist-folder", &playlist.id))
                            .selected_text(current_folder_name)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut target_folder_id, None, "À la racine");
                                for (folder_id, folder_name, _, _, _) in &folder_rows {
                                    ui.selectable_value(
                                        &mut target_folder_id,
                                        Some(folder_id.clone()),
                                        folder_name,
                                    );
                                }
                            });
                        if target_folder_id != playlist.folder_id {
                            move_playlist = Some((playlist.id.clone(), target_folder_id.clone()));
                        }

                        let siblings: Vec<_> = playlist_rows
                            .iter()
                            .filter(|row| row.4.as_deref() == playlist.folder_id.as_deref())
                            .collect();
                        let position = siblings
                            .iter()
                            .position(|row| row.0 == playlist.id)
                            .unwrap_or(0);
                        if ui
                            .add_enabled(position > 0, egui::Button::new("↑"))
                            .clicked()
                        {
                            reorder_playlist = Some((playlist.id.clone(), -1));
                        }
                        if ui
                            .add_enabled(position + 1 < siblings.len(), egui::Button::new("↓"))
                            .clicked()
                        {
                            reorder_playlist = Some((playlist.id.clone(), 1));
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (index, track) in playlist.tracks.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let title = if track.title.is_empty() {
                                    Path::new(&track.path)
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned()
                                } else {
                                    track.title.clone()
                                };
                                ui.label(title);
                                if !playlist.is_favorites && ui.small_button("Retirer").clicked() {
                                    remove_track = Some((playlist.id.clone(), index));
                                }
                            });
                        }
                    });
                } else if self.custom_playlists.playlists.is_empty() {
                    ui.heading("Sélectionnez une playlist");
                    ui.label(
                        egui::RichText::new("Les playlists personnalisées apparaîtront ici.")
                            .color(TEXT_SECONDARY),
                    );
                } else {
                    ui.heading("Sélectionnez une playlist");
                }
            });
        });
        if let Some(id) = selected_id {
            self.selected_custom_playlist_id = Some(id);
            self.selected_custom_folder_id = None;
        }
        if let Some(id) = selected_folder_id {
            self.selected_custom_folder_id = Some(id);
            self.selected_custom_playlist_id = None;
        }
        if create_playlist {
            self.open_playlist_name_editor(None);
        }
        if create_folder {
            self.open_folder_name_editor(None);
        }
        if export_playlists {
            self.export_custom_playlists();
        }
        if let Some(id) = rename_playlist {
            self.open_playlist_name_editor(Some(&id));
        }
        if let Some(id) = rename_folder {
            self.open_folder_name_editor(Some(&id));
        }
        if let Some(id) = load_playlist {
            self.playlist_load_confirmation = Some(PlaylistLoadConfirmation {
                playlist_id: id,
                mode: PlaylistLoadMode::Replace,
            });
        }
        if let Some(id) = add_queue {
            self.add_queue_to_custom_playlist(&id);
        }
        if let Some((id, index)) = remove_track {
            self.remove_track_from_custom_playlist(&id, index);
        }
        if let Some((id, moods)) = update_moods {
            self.set_playlist_moods(&id, &moods);
        }
        if let Some(id) = request_delete {
            self.delete_playlist_confirmation = Some(id);
        }
        if let Some(id) = request_delete_folder {
            self.delete_folder_confirmation = Some(id);
        }
        if let Some((id, expanded)) = toggle_folder {
            self.toggle_custom_folder(&id, expanded);
        }
        if let Some((playlist_id, folder_id)) = move_playlist {
            self.move_playlist_to_folder(&playlist_id, folder_id.as_deref());
        }
        if let Some((id, direction)) = reorder_playlist {
            self.reorder_custom_playlist(&id, direction);
        }
        if let Some((id, direction)) = reorder_folder {
            self.reorder_custom_folder(&id, direction);
        }
        self.draw_playlist_dialogs(ui.ctx());
        if let Some(message) = self.error_message.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(egui::Color32::from_rgb(255, 115, 115), message);
                if ui.small_button("×").clicked() {
                    self.error_message = None;
                }
            });
        }
        if let Some(feedback) = &self.folder_scan_feedback {
            ui.label(egui::RichText::new(feedback).color(TEXT_SECONDARY));
        }
    }

    fn draw_playlist_dialogs(&mut self, context: &egui::Context) {
        let mut editor_open = true;
        let mut submit_editor = false;
        let mut close_editor = false;
        if let Some(editor) = &mut self.playlist_name_editor {
            let title = if editor.playlist_id.is_some() {
                "Renommer la playlist"
            } else {
                "Créer une playlist"
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .open(&mut editor_open)
                .show(context, |ui| {
                    ui.label("Nom");
                    let response = ui.text_edit_singleline(&mut editor.name);
                    if response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    {
                        submit_editor = true;
                    }
                    if let Some(error) = &editor.error {
                        ui.colored_label(egui::Color32::from_rgb(255, 115, 115), error);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Enregistrer").clicked() {
                            submit_editor = true;
                        }
                        if ui.button("Annuler").clicked() {
                            close_editor = true;
                        }
                    });
                });
        }
        if submit_editor {
            self.submit_playlist_name_editor();
        } else if close_editor || !editor_open {
            self.playlist_name_editor = None;
        }

        let mut folder_editor_open = true;
        let mut submit_folder_editor = false;
        let mut close_folder_editor = false;
        if let Some(editor) = &mut self.folder_name_editor {
            let title = if editor.folder_id.is_some() {
                "Renommer le dossier"
            } else {
                "Créer un dossier"
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .open(&mut folder_editor_open)
                .show(context, |ui| {
                    ui.label("Nom");
                    let response = ui.text_edit_singleline(&mut editor.name);
                    if response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    {
                        submit_folder_editor = true;
                    }
                    if let Some(error) = &editor.error {
                        ui.colored_label(egui::Color32::from_rgb(255, 115, 115), error);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Enregistrer").clicked() {
                            submit_folder_editor = true;
                        }
                        if ui.button("Annuler").clicked() {
                            close_folder_editor = true;
                        }
                    });
                });
        }
        if submit_folder_editor {
            self.submit_folder_name_editor();
        } else if close_folder_editor || !folder_editor_open {
            self.folder_name_editor = None;
        }

        let playlist_load_name = self
            .playlist_load_confirmation
            .as_ref()
            .and_then(|pending| {
                self.custom_playlists
                    .playlists
                    .iter()
                    .find(|playlist| playlist.id == pending.playlist_id)
            })
            .map(|playlist| playlist.name.clone());
        let mut load_confirmation_open = true;
        let mut confirm_load = false;
        let mut cancel_load = false;
        if let Some(pending) = &mut self.playlist_load_confirmation {
            egui::Window::new("Charger la playlist")
                .collapsible(false)
                .resizable(false)
                .open(&mut load_confirmation_open)
                .show(context, |ui| {
                    if let Some(name) = &playlist_load_name {
                        ui.label(format!("Que faire avec « {name} » ?"));
                    } else {
                        ui.label("Cette playlist n’existe plus.");
                    }
                    ui.radio_value(
                        &mut pending.mode,
                        PlaylistLoadMode::Replace,
                        "Remplacer la file actuelle et lancer la lecture",
                    );
                    ui.radio_value(
                        &mut pending.mode,
                        PlaylistLoadMode::Append,
                        "Ajouter à la suite de la file actuelle",
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(playlist_load_name.is_some(), egui::Button::new("Charger"))
                            .clicked()
                        {
                            confirm_load = true;
                        }
                        if ui.button("Annuler").clicked() {
                            cancel_load = true;
                        }
                    });
                });
        }
        if confirm_load {
            if let Some(pending) = self.playlist_load_confirmation.take() {
                self.load_custom_playlist_with_mode(&pending.playlist_id, pending.mode);
            }
        } else if cancel_load || !load_confirmation_open {
            self.playlist_load_confirmation = None;
        }

        let mut confirmation_open = true;
        let mut confirm_delete = false;
        let mut cancel_delete = false;
        if let Some(playlist_id) = &self.delete_playlist_confirmation {
            let playlist_name = self
                .custom_playlists
                .playlists
                .iter()
                .find(|playlist| &playlist.id == playlist_id)
                .map_or("cette playlist", |playlist| playlist.name.as_str());
            egui::Window::new("Confirmer la suppression")
                .collapsible(false)
                .resizable(false)
                .open(&mut confirmation_open)
                .show(context, |ui| {
                    ui.label(format!("Supprimer définitivement « {playlist_name} » ?"));
                    ui.horizontal(|ui| {
                        if ui.button("Supprimer").clicked() {
                            confirm_delete = true;
                        }
                        if ui.button("Annuler").clicked() {
                            cancel_delete = true;
                        }
                    });
                });
        }
        if confirm_delete {
            self.delete_selected_custom_playlist();
        } else if cancel_delete || !confirmation_open {
            self.delete_playlist_confirmation = None;
        }

        let mut folder_confirmation_open = true;
        let mut confirm_folder_delete = false;
        let mut cancel_folder_delete = false;
        if let Some(folder_id) = &self.delete_folder_confirmation {
            let folder_name = self
                .custom_playlists
                .folders
                .iter()
                .find(|folder| &folder.id == folder_id)
                .map_or("ce dossier", |folder| folder.name.as_str());
            egui::Window::new("Confirmer la suppression du dossier")
                .collapsible(false)
                .resizable(false)
                .open(&mut folder_confirmation_open)
                .show(context, |ui| {
                    ui.label(format!(
                        "Supprimer « {folder_name} » ? Les playlists seront déplacées à la racine."
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Supprimer").clicked() {
                            confirm_folder_delete = true;
                        }
                        if ui.button("Annuler").clicked() {
                            cancel_folder_delete = true;
                        }
                    });
                });
        }
        if confirm_folder_delete {
            self.delete_selected_custom_folder();
        } else if cancel_folder_delete || !folder_confirmation_open {
            self.delete_folder_confirmation = None;
        }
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
            let mut select_library_folder = None;
            let mut add_library_folder = false;
            let mut remove_library_folder = false;
            let mut refresh_library_index = false;
            let mut cancel_library_index = false;
            ui.group(|ui| {
                ui.label("Dossiers musicaux indexés pour la recherche");
                egui::ScrollArea::vertical()
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for (index, folder) in self.library_folders.iter().enumerate() {
                            if ui
                                .selectable_label(
                                    self.selected_library_folder == Some(index),
                                    folder.display().to_string(),
                                )
                                .clicked()
                            {
                                select_library_folder = Some(index);
                            }
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.library_scan.is_none(),
                            egui::Button::new("＋ Ajouter un dossier"),
                        )
                        .clicked()
                    {
                        add_library_folder = true;
                    }
                    if ui
                        .add_enabled(
                            self.library_scan.is_none() && self.selected_library_folder.is_some(),
                            egui::Button::new("－ Retirer"),
                        )
                        .clicked()
                    {
                        remove_library_folder = true;
                    }
                    if ui
                        .add_enabled(
                            self.library_scan.is_none() && !self.library_folders.is_empty(),
                            egui::Button::new("Rafraîchir l’index"),
                        )
                        .clicked()
                    {
                        refresh_library_index = true;
                    }
                    if let Some(scan) = &self.library_scan {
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
                            cancel_library_index = true;
                        }
                    }
                });
                if let Some(feedback) = &self.library_scan_feedback {
                    let (summary, details) = feedback
                        .split_once(" Détails : ")
                        .unwrap_or((feedback.as_str(), ""));
                    let color = if summary.starts_with("Échec")
                        || (summary.contains("erreur(s).") && !summary.contains("0 erreur(s)."))
                    {
                        egui::Color32::from_rgb(255, 155, 125)
                    } else {
                        TEXT_SECONDARY
                    };
                    ui.label(egui::RichText::new(summary).color(color));
                    if !details.is_empty() {
                        ui.collapsing("Détails de l’indexation", |ui| {
                            ui.label(details);
                        });
                    }
                }
            });
            if let Some(index) = select_library_folder {
                self.selected_library_folder = Some(index);
            }
            if add_library_folder {
                self.add_library_folder();
            }
            if remove_library_folder {
                self.remove_selected_library_folder();
            }
            if refresh_library_index {
                self.start_library_index_scan();
            }
            if cancel_library_index {
                self.cancel_library_index_scan();
            }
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

fn build_search_results(
    query: &str,
    tracks: &[Track],
    playlists: &[CustomPlaylist],
    limit_per_section: usize,
) -> Vec<SearchResult> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || limit_per_section == 0 {
        return Vec::new();
    }

    let mut results = Vec::new();
    for track in tracks
        .iter()
        .filter(|track| {
            track.title.to_lowercase().contains(&query)
                || track.artist.to_lowercase().contains(&query)
                || track.album.to_lowercase().contains(&query)
        })
        .take(limit_per_section)
    {
        let title = if track.title.is_empty() {
            Path::new(&track.path)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            track.title.clone()
        };
        results.push(SearchResult {
            section: "Pistes",
            title,
            detail: track.artist.clone(),
            action: SearchAction::PlayTrack(track.clone()),
        });
    }

    let mut albums: Vec<(String, Vec<Track>)> = Vec::new();
    let mut artists: Vec<(String, Vec<Track>)> = Vec::new();
    for track in tracks {
        if !track.album.is_empty() && track.album.to_lowercase().contains(&query) {
            if let Some((_, group)) = albums.iter_mut().find(|(name, _)| name == &track.album) {
                group.push(track.clone());
            } else {
                albums.push((track.album.clone(), vec![track.clone()]));
            }
        }
        if !track.artist.is_empty() && track.artist.to_lowercase().contains(&query) {
            if let Some((_, group)) = artists.iter_mut().find(|(name, _)| name == &track.artist) {
                group.push(track.clone());
            } else {
                artists.push((track.artist.clone(), vec![track.clone()]));
            }
        }
    }

    for (name, group) in albums.into_iter().take(limit_per_section) {
        let label = format!("Album « {name} »");
        results.push(SearchResult {
            section: "Albums",
            title: name,
            detail: group
                .first()
                .map_or_else(String::new, |track| track.artist.clone()),
            action: SearchAction::PlayCollection {
                label,
                tracks: group,
            },
        });
    }
    for (name, group) in artists.into_iter().take(limit_per_section) {
        let count = group.len();
        results.push(SearchResult {
            section: "Artistes",
            title: name.clone(),
            detail: format!("{count} piste{}", if count == 1 { "" } else { "s" }),
            action: SearchAction::PlayCollection {
                label: format!("Artiste « {name} »"),
                tracks: group,
            },
        });
    }

    for playlist in playlists
        .iter()
        .filter(|playlist| playlist.name.to_lowercase().contains(&query))
        .take(limit_per_section)
    {
        let count = playlist.tracks.len();
        results.push(SearchResult {
            section: "Playlists",
            title: playlist.name.clone(),
            detail: format!("{count} piste{}", if count == 1 { "" } else { "s" }),
            action: SearchAction::OpenPlaylist(playlist.id.clone()),
        });
    }
    results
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
        self.poll_folder_scan();
        self.poll_library_index_scan();
        self.poll_track_metadata(context);
        self.receive_player_events();
        let dropped_files = context.input(|input| input.raw.dropped_files.clone());
        for file in dropped_files {
            if let Some(path) = file.path {
                match classify_media_file(&path) {
                    MediaKind::Audio => self.add_files([path]),
                    MediaKind::Video => {
                        self.error_message = Some(
                            "vidéo reconnue, mais l’import vidéo attend le moteur de lecture"
                                .to_owned(),
                        );
                    }
                    MediaKind::Unsupported => {
                        self.error_message = Some("format audio non pris en charge".to_owned());
                    }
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
            if let Some(scan) = &self.library_scan {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(
                        egui::RichText::new(format!(
                            "Indexation de la bibliothèque — {}",
                            scan.progress
                        ))
                        .size(10.0)
                        .color(TEXT_SECONDARY),
                    );
                });
            }
            if let Some(warning) = &self.persistence_warning {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 190, 90),
                    egui::RichText::new(warning).size(10.0),
                );
            }
        });
        self.capture_window_state(context);
        self.save_session_if_needed(false);
        context.request_repaint_after(Duration::from_millis(100));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session_if_needed(true);
    }
}

fn is_audio_file(path: &Path) -> bool {
    classify_media_file(path) == MediaKind::Audio
}

fn spawn_folder_scan(folder: PathBuf) -> io::Result<FolderScan> {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (event_sender, events) = mpsc::channel();
    let progress_sender = event_sender.clone();
    let worker = thread::Builder::new()
        .name("solarsound-folder-scan".to_owned())
        .spawn(move || {
            let result = collect_audio_files(&folder, &worker_cancel, |directories, files| {
                if progress_sender
                    .send(FolderScanEvent::Progress {
                        directories_scanned: directories,
                        files_found: files,
                    })
                    .is_err()
                {
                    worker_cancel.store(true, Ordering::Release);
                }
            });
            let _ = event_sender.send(FolderScanEvent::Finished(result));
        })?;

    Ok(FolderScan {
        cancel,
        events,
        worker: Some(worker),
        directories_scanned: 0,
        files_found: 0,
        cancel_requested: false,
    })
}

fn spawn_library_index_scan(folders: Vec<PathBuf>) -> io::Result<LibraryIndexScan> {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let (event_sender, events) = mpsc::channel();
    let progress_sender = event_sender.clone();
    let worker = thread::Builder::new()
        .name("solarsound-library-index".to_owned())
        .spawn(move || {
            let result = scan_library_index(&folders, &worker_cancel, |message| {
                if progress_sender
                    .send(LibraryIndexEvent::Progress { message })
                    .is_err()
                {
                    worker_cancel.store(true, Ordering::Release);
                }
            });
            let _ = event_sender.send(LibraryIndexEvent::Finished(Ok(result)));
        })?;

    Ok(LibraryIndexScan {
        cancel,
        events,
        worker: Some(worker),
        progress: "Préparation de l’indexation…".to_owned(),
        cancel_requested: false,
    })
}

fn scan_library_index(
    folders: &[PathBuf],
    cancel: &AtomicBool,
    mut report_progress: impl FnMut(String),
) -> LibraryIndexOutcome {
    let mut files = Vec::new();
    let mut seen_files = HashSet::new();
    let mut duplicate_paths = 0;
    let mut error_count = 0;
    let mut error_details = Vec::new();
    let mut directories_scanned = 0;

    for folder in folders {
        if cancel.load(Ordering::Acquire) {
            return LibraryIndexOutcome::Cancelled;
        }
        let mut root_directories = 0;
        let scan = collect_audio_files(folder, cancel, |directories, files_found| {
            root_directories = directories;
            report_progress(format!(
                "Parcours : {} dossier(s), {} fichier(s) audio trouvé(s)",
                directories_scanned + directories,
                files.len() + files_found
            ));
        });
        match scan {
            Ok(FolderScanResult::Completed(folder_files)) => {
                for path in folder_files {
                    match std::fs::canonicalize(&path) {
                        Ok(canonical_path) if seen_files.insert(canonical_path.clone()) => {
                            files.push(canonical_path);
                        }
                        Ok(_) => duplicate_paths += 1,
                        Err(error) => {
                            error_count += 1;
                            if error_details.len() < 5 {
                                error_details.push(format!("{} : {error}", path.display()));
                            }
                        }
                    }
                }
            }
            Ok(FolderScanResult::Cancelled) => return LibraryIndexOutcome::Cancelled,
            Err(error) => {
                error_count += 1;
                if error_details.len() < 5 {
                    error_details.push(format!("{} : {error}", folder.display()));
                }
            }
        }
        directories_scanned += root_directories;
    }

    files.sort();
    let total_files = files.len();
    report_progress(format!(
        "Lecture des métadonnées : 0/{total_files} fichier(s)"
    ));
    let mut tracks = Vec::with_capacity(total_files);
    for (index, path) in files.into_iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return LibraryIndexOutcome::Cancelled;
        }
        let file_size = match std::fs::metadata(&path) {
            Ok(metadata) => metadata.len(),
            Err(error) => {
                error_count += 1;
                if error_details.len() < 5 {
                    error_details.push(format!("{} : {error}", path.display()));
                }
                continue;
            }
        };
        let metadata = match read_audio_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                error_count += 1;
                if error_details.len() < 5 {
                    error_details.push(format!("{} : {error}", path.display()));
                }
                AudioMetadata::default()
            }
        };
        tracks.push(Track {
            path: path.to_string_lossy().into_owned(),
            title: if metadata.title.is_empty() {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                metadata.title
            },
            artist: metadata.artist,
            album: metadata.album,
            duration: metadata.duration_seconds,
            bpm: metadata.bpm,
            genre: metadata.genre,
            file_size: Some(file_size),
            ..Track::default()
        });
        let completed = index + 1;
        if completed % 5 == 0 || completed == total_files {
            report_progress(format!(
                "Lecture des métadonnées : {completed}/{total_files} fichier(s)"
            ));
        }
    }

    LibraryIndexOutcome::Completed(LibraryIndexResult {
        tracks,
        duplicate_paths,
        error_count,
        error_details,
    })
}

fn collect_audio_files(
    folder: &Path,
    cancel: &AtomicBool,
    mut report_progress: impl FnMut(usize, usize),
) -> io::Result<FolderScanResult> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    let mut visited_directories = HashSet::new();
    let mut directories_scanned = 0;
    let mut entries_scanned = 0;

    while let Some(directory) = pending.pop() {
        if cancel.load(Ordering::Acquire) {
            return Ok(FolderScanResult::Cancelled);
        }
        let canonical_directory = std::fs::canonicalize(&directory)?;
        if !visited_directories.insert(canonical_directory) {
            continue;
        }

        directories_scanned += 1;
        report_progress(directories_scanned, files.len());
        if cancel.load(Ordering::Acquire) {
            return Ok(FolderScanResult::Cancelled);
        }
        for entry in std::fs::read_dir(directory)? {
            if cancel.load(Ordering::Acquire) {
                return Ok(FolderScanResult::Cancelled);
            }
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_dir() || (file_type.is_symlink() && path.is_dir()) {
                pending.push(path);
            } else if (file_type.is_file() || file_type.is_symlink()) && is_audio_file(&path) {
                files.push(path);
            }
            entries_scanned += 1;
            if entries_scanned % 128 == 0 {
                report_progress(directories_scanned, files.len());
            }
        }
        if cancel.load(Ordering::Acquire) {
            return Ok(FolderScanResult::Cancelled);
        }
        report_progress(directories_scanned, files.len());
    }

    files.sort();
    Ok(FolderScanResult::Completed(files))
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

fn playback_progress(position: Duration, duration: Option<Duration>) -> f32 {
    duration
        .filter(|duration| !duration.is_zero())
        .map(|duration| (position.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0) as f32)
        .unwrap_or(0.0)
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

fn next_playback_index(
    current: Option<usize>,
    selected: Option<usize>,
    playlist_len: usize,
    order: PlaybackOrder,
    loop_mode: LoopMode,
    shuffle_order: &[usize],
    shuffle_position: Option<usize>,
) -> Option<usize> {
    let active_index = current.or(selected);
    if playlist_len == 0 {
        return None;
    }
    if loop_mode == LoopMode::One {
        return active_index;
    }

    match order {
        PlaybackOrder::Sequential => next_playlist_index(current, selected, playlist_len)
            .or_else(|| (loop_mode == LoopMode::All).then_some(0)),
        PlaybackOrder::Random => {
            let next_position = shuffle_position.map_or(0, |position| position.saturating_add(1));
            if let Some(index) = shuffle_order.get(next_position) {
                Some(*index)
            } else if loop_mode == LoopMode::All {
                shuffle_order.first().copied()
            } else {
                None
            }
        }
    }
}

fn previous_playback_index(
    current: Option<usize>,
    selected: Option<usize>,
    playlist_len: usize,
    order: PlaybackOrder,
    loop_mode: LoopMode,
    shuffle_order: &[usize],
    shuffle_position: Option<usize>,
) -> Option<usize> {
    if playlist_len == 0 {
        return None;
    }
    let active_index = current.or(selected);
    if loop_mode == LoopMode::One {
        return active_index;
    }

    match order {
        PlaybackOrder::Sequential => {
            let previous = previous_playlist_index(active_index, None);
            previous.or_else(|| {
                (loop_mode == LoopMode::All && active_index.is_some()).then_some(playlist_len - 1)
            })
        }
        PlaybackOrder::Random => {
            let position = shuffle_position?;
            if let Some(previous) = position.checked_sub(1) {
                shuffle_order.get(previous).copied()
            } else if loop_mode == LoopMode::All {
                shuffle_order.last().copied()
            } else {
                None
            }
        }
    }
}

fn shuffled_indices(length: usize) -> Vec<usize> {
    let random_state = RandomState::new();
    let mut indices: Vec<_> = (0..length).collect();
    indices.sort_by_key(|index| random_state.hash_one(index));
    indices
}

fn moved_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < to && index > from && index <= to {
        index - 1
    } else if to < from && index >= to && index < from {
        index + 1
    } else {
        index
    }
}

fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= items.len() || to >= items.len() || from == to {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

#[cfg(test)]
mod tests {
    use super::{
        add_paths_to_custom_playlist, append_paths_to_queue, available_playlist_paths,
        build_search_results, classify_media_file, collect_audio_files, create_custom_playlist,
        create_playlist_folder, delete_custom_playlist, delete_playlist_folder,
        favorites_playlist_index, format_duration, gain_to_python_volume, generate_mood_mix,
        is_favorite_path, loop_mode_value, move_item, move_playlist_folder_step,
        move_playlist_step, move_playlist_to_folder, moved_index, next_loop_mode,
        next_playback_index, next_playlist_index, play_mode_value, playback_modes,
        playback_progress, previous_playback_index, previous_playlist_index, python_volume_to_gain,
        remove_custom_playlist_track, rename_custom_playlist, rename_playlist_folder,
        scan_library_index, set_custom_playlist_moods, set_playlist_folder_expanded,
        shuffled_indices, spawn_folder_scan, startup_resume_position, toggle_favorite,
        FolderScanEvent, FolderScanResult, LibraryIndexOutcome, LoopMode, MediaKind, PlaybackOrder,
        SearchAction, TrackMetadataLoader,
    };
    use crate::ui::playback_state_label;
    use solarsound::domain::{CustomPlaylist, PlaylistLibrary, Track};
    use solarsound::player::PlaybackState;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn temporary_folder() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder = std::env::temp_dir().join(format!("solarsound-ui-test-{unique}"));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn write_test_wave(path: &PathBuf) {
        let sample_rate = 8_000_u32;
        let samples = vec![0_i16; sample_rate as usize];
        let data_len = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }

        fs::write(path, wav).unwrap();
    }

    #[test]
    fn global_search_matches_tracks_albums_artists_and_playlists() {
        let tracks = vec![
            Track {
                path: "blue-morning.wav".to_owned(),
                title: "Blue Morning".to_owned(),
                artist: "The Comets".to_owned(),
                album: "Blue Sky".to_owned(),
                ..Track::default()
            },
            Track {
                path: "later.wav".to_owned(),
                title: "Later".to_owned(),
                artist: "The Comets".to_owned(),
                album: "Blue Sky".to_owned(),
                ..Track::default()
            },
        ];
        let playlists = vec![CustomPlaylist {
            id: "blue-mix".to_owned(),
            name: "Blue Mix".to_owned(),
            ..CustomPlaylist::default()
        }];

        let blue_results = build_search_results("  BLUE ", &tracks, &playlists, 8);
        assert!(blue_results
            .iter()
            .any(|result| { result.section == "Pistes" && result.title == "Blue Morning" }));
        assert!(blue_results.iter().any(|result| {
            result.section == "Albums"
                && result.title == "Blue Sky"
                && matches!(
                    &result.action,
                    SearchAction::PlayCollection { tracks, .. } if tracks.len() == 2
                )
        }));
        assert!(blue_results.iter().any(|result| {
            result.section == "Playlists"
                && result.title == "Blue Mix"
                && result.action == SearchAction::OpenPlaylist("blue-mix".to_owned())
        }));

        let artist_results = build_search_results("comets", &tracks, &playlists, 8);
        assert!(artist_results.iter().any(|result| {
            result.section == "Artistes"
                && result.title == "The Comets"
                && matches!(
                    &result.action,
                    SearchAction::PlayCollection { tracks, .. } if tracks.len() == 2
                )
        }));
        assert!(build_search_results(" ", &tracks, &playlists, 8).is_empty());
    }

    #[test]
    fn library_index_scan_reports_progress_errors_and_duplicate_paths() {
        let folder = temporary_folder();
        write_test_wave(&folder.join("valid.wav"));
        fs::write(folder.join("broken.wav"), b"invalid").unwrap();
        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();
        let outcome = scan_library_index(&[folder.clone(), folder.clone()], &cancel, |message| {
            progress.push(message)
        });

        let LibraryIndexOutcome::Completed(index) = outcome else {
            panic!("library scan should complete");
        };
        assert_eq!(index.tracks.len(), 2);
        assert_eq!(index.duplicate_paths, 2);
        assert_eq!(index.error_count, 1);
        assert!(index
            .error_details
            .iter()
            .any(|detail| detail.contains("broken.wav")));
        assert!(progress
            .iter()
            .any(|message| message.starts_with("Lecture des métadonnées")));
        assert!(index
            .tracks
            .iter()
            .any(|track| track.title == "valid" && track.file_size.is_some()));

        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn library_index_scan_observes_cancellation_before_traversal() {
        let cancel = AtomicBool::new(true);
        let outcome = scan_library_index(&[PathBuf::from("unused")], &cancel, |_| {});
        assert!(matches!(outcome, LibraryIndexOutcome::Cancelled));
    }

    #[test]
    fn scans_audio_files_recursively_and_reports_progress() {
        let folder = temporary_folder();
        let nested = folder.join("nested");
        fs::create_dir_all(&nested).unwrap();
        let root_track = folder.join("root.MP3");
        let nested_track = nested.join("track.wav");
        fs::write(&root_track, []).unwrap();
        fs::write(&nested_track, []).unwrap();
        fs::write(nested.join("notes.txt"), []).unwrap();
        let mut progress = Vec::new();

        let result = collect_audio_files(&folder, &AtomicBool::new(false), |directories, files| {
            progress.push((directories, files));
        })
        .unwrap();
        let FolderScanResult::Completed(mut tracks) = result else {
            panic!("l’analyse ne devait pas être annulée");
        };
        let mut expected_tracks = vec![root_track, nested_track];
        tracks.sort();
        expected_tracks.sort();
        assert_eq!(tracks, expected_tracks);
        assert_eq!(progress.last(), Some(&(2, 2)));

        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn loads_queue_metadata_on_a_background_worker() {
        let folder = temporary_folder();
        let path = folder.join("background-track.wav");
        write_test_wave(&path);
        let cover = image::RgbaImage::from_pixel(2, 2, image::Rgba([90, 80, 70, 255]));
        let mut encoded_cover = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(cover)
            .write_to(&mut encoded_cover, image::ImageFormat::Png)
            .unwrap();
        fs::write(folder.join("front-cover.png"), encoded_cover.get_ref()).unwrap();
        let loader = TrackMetadataLoader::new().unwrap();

        loader.request(path.clone()).unwrap();
        let event = loader.events.recv_timeout(Duration::from_secs(3)).unwrap();

        assert_eq!(event.path, path);
        let metadata = event.result.unwrap();
        assert_eq!(metadata.display.title, "background-track");
        assert_eq!(metadata.display.duration, Some(Duration::from_secs(1)));
        let thumbnail = metadata.cover_thumbnail.unwrap();
        assert_eq!(thumbnail.size, [2, 2]);
        assert_eq!(&thumbnail.rgba[..4], &[90, 80, 70, 255]);
        assert!(metadata.cover_error.is_none());
        drop(loader);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn cancels_folder_scan_when_requested_from_a_progress_update() {
        let folder = temporary_folder();
        let cancellation = AtomicBool::new(false);
        let result = collect_audio_files(&folder, &cancellation, |_, _| {
            cancellation.store(true, Ordering::Release);
        })
        .unwrap();

        assert!(matches!(result, FolderScanResult::Cancelled));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn background_folder_scan_sends_progress_and_the_completed_file_list() {
        let folder = temporary_folder();
        let track = folder.join("track.ogg");
        fs::write(&track, []).unwrap();
        let scan = spawn_folder_scan(folder.clone()).unwrap();
        let mut saw_progress = false;
        let tracks = loop {
            match scan.events.recv_timeout(Duration::from_secs(2)).unwrap() {
                FolderScanEvent::Progress {
                    directories_scanned,
                    files_found,
                } => {
                    assert_eq!(directories_scanned, 1);
                    saw_progress = true;
                    assert!(files_found <= 1);
                }
                FolderScanEvent::Finished(Ok(FolderScanResult::Completed(tracks))) => {
                    break tracks;
                }
                FolderScanEvent::Finished(Ok(FolderScanResult::Cancelled)) => {
                    panic!("l’analyse en arrière-plan ne devait pas être annulée");
                }
                FolderScanEvent::Finished(Err(error)) => panic!("erreur de scan : {error}"),
            }
        };
        assert!(saw_progress);
        assert_eq!(tracks, vec![track]);

        drop(scan);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn favorites_adopt_legacy_playlist_and_toggle_track_by_normalized_path() {
        let folder = temporary_folder();
        let path = folder.join("song.mp3");
        let track = Track {
            path: path.to_string_lossy().into_owned(),
            title: "song".to_owned(),
            ..Default::default()
        };
        let mut library = PlaylistLibrary {
            playlists: vec![CustomPlaylist {
                id: "legacy-favorites".to_owned(),
                name: "Mes coups de coeur".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        };

        assert_eq!(favorites_playlist_index(&library), Some(0));
        assert!(toggle_favorite(&mut library, &track).unwrap());
        assert!(library.playlists[0].is_favorites);
        assert!(is_favorite_path(&library, &track.path).unwrap());
        assert!(!toggle_favorite(&mut library, &track).unwrap());
        assert!(library.playlists[0].tracks.is_empty());

        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn favorites_create_unique_python_compatible_playlist_when_missing() {
        let folder = temporary_folder();
        let track = Track {
            path: folder.join("song.mp3").to_string_lossy().into_owned(),
            title: "song".to_owned(),
            ..Default::default()
        };
        let mut library = PlaylistLibrary {
            playlists: vec![CustomPlaylist {
                id: "favorites".to_owned(),
                name: "Autre playlist".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        };

        assert!(toggle_favorite(&mut library, &track).unwrap());
        let favorites = &library.playlists[1];
        assert_eq!(favorites.id, "favorites-1");
        assert_eq!(favorites.name, "Mes coups de coeur");
        assert!(favorites.is_favorites);
        assert_eq!(favorites.tracks, vec![track]);

        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn classifies_supported_audio_video_and_unknown_extensions() {
        assert_eq!(
            classify_media_file(PathBuf::from("track.MP3").as_path()),
            MediaKind::Audio
        );
        assert_eq!(
            classify_media_file(PathBuf::from("clip.MKV").as_path()),
            MediaKind::Video
        );
        assert_eq!(
            classify_media_file(PathBuf::from("unknown.opus").as_path()),
            MediaKind::Unsupported
        );
    }

    #[test]
    fn playlist_loading_skips_missing_video_and_unsupported_media() {
        let folder = temporary_folder();
        let available = folder.join("available.mp3");
        fs::write(&available, []).unwrap();
        let missing = folder.join("missing.mp3");
        let video = folder.join("clip.mp4");
        fs::write(&video, []).unwrap();
        let unsupported = folder.join("unsupported.opus");
        fs::write(&unsupported, []).unwrap();
        let tracks = vec![
            Track {
                path: available.to_string_lossy().into_owned(),
                ..Default::default()
            },
            Track {
                path: missing.to_string_lossy().into_owned(),
                ..Default::default()
            },
            Track {
                path: video.to_string_lossy().into_owned(),
                ..Default::default()
            },
            Track {
                path: unsupported.to_string_lossy().into_owned(),
                ..Default::default()
            },
        ];

        let availability = available_playlist_paths(&tracks);
        assert_eq!(availability.paths, vec![available]);
        assert_eq!(availability.missing, 1);
        assert_eq!(availability.videos, 1);
        assert_eq!(availability.unsupported, 1);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn appending_a_playlist_keeps_the_existing_queue_and_adds_paths_in_order() {
        let mut queue = vec![PathBuf::from("current.mp3")];
        append_paths_to_queue(
            &mut queue,
            [PathBuf::from("first.mp3"), PathBuf::from("second.mp3")],
        );

        assert_eq!(
            queue,
            vec![
                PathBuf::from("current.mp3"),
                PathBuf::from("first.mp3"),
                PathBuf::from("second.mp3")
            ]
        );
    }

    #[test]
    fn custom_playlist_can_be_created_renamed_and_deleted() {
        let mut library = PlaylistLibrary::default();
        let playlist_id = create_custom_playlist(&mut library, "  Road trip  ").unwrap();
        assert_eq!(library.playlists[0].name, "Road trip");
        assert_eq!(library.playlists[0].order, 0);

        rename_custom_playlist(&mut library, &playlist_id, "Evening").unwrap();
        assert_eq!(library.playlists[0].name, "Evening");
        assert!(rename_custom_playlist(&mut library, &playlist_id, "  ").is_err());
        delete_custom_playlist(&mut library, &playlist_id).unwrap();
        assert!(library.playlists.is_empty());
        assert!(create_custom_playlist(&mut library, " ").is_err());
    }

    #[test]
    fn custom_playlist_editing_keeps_favorites_protected() {
        let mut library = PlaylistLibrary {
            playlists: vec![CustomPlaylist {
                id: "favorites".to_owned(),
                name: "Mes coups de coeur".to_owned(),
                is_favorites: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(rename_custom_playlist(&mut library, "favorites", "Autre").is_err());
        assert!(delete_custom_playlist(&mut library, "favorites").is_err());
        assert!(add_paths_to_custom_playlist(&mut library, "favorites", &[]).is_err());
        assert!(remove_custom_playlist_track(&mut library, "favorites", 0).is_err());
        assert_eq!(library.playlists.len(), 1);
        assert_eq!(library.playlists[0].name, "Mes coups de coeur");
    }

    #[test]
    fn custom_playlist_add_ignores_missing_and_duplicate_paths_and_removes_track() {
        let folder = temporary_folder();
        let existing = folder.join("song.wav");
        write_test_wave(&existing);
        let mut library = PlaylistLibrary::default();
        let playlist_id = create_custom_playlist(&mut library, "Road trip").unwrap();
        assert_eq!(
            add_paths_to_custom_playlist(
                &mut library,
                &playlist_id,
                &[
                    existing.clone(),
                    existing.clone(),
                    folder.join("missing.wav")
                ],
            )
            .unwrap(),
            1
        );
        assert_eq!(library.playlists[0].tracks[0].title, "song");
        assert_eq!(
            library.playlists[0].tracks[0].file_size,
            Some(fs::metadata(&existing).unwrap().len())
        );
        assert_eq!(library.playlists[0].tracks[0].duration, 1.0);
        remove_custom_playlist_track(&mut library, &playlist_id, 0).unwrap();
        assert!(library.playlists[0].tracks.is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn playlist_folders_move_reorder_collapse_and_preserve_playlists_on_delete() {
        let mut library = PlaylistLibrary::default();
        let root_playlist = create_custom_playlist(&mut library, "Root").unwrap();
        let folder = create_playlist_folder(&mut library, "Mixes").unwrap();
        let other_folder = create_playlist_folder(&mut library, "Archive").unwrap();
        let first = create_custom_playlist(&mut library, "First").unwrap();
        let second = create_custom_playlist(&mut library, "Second").unwrap();

        move_playlist_to_folder(&mut library, &first, Some(&folder)).unwrap();
        move_playlist_to_folder(&mut library, &second, Some(&folder)).unwrap();
        assert_eq!(
            library
                .playlists
                .iter()
                .find(|playlist| playlist.id == first)
                .unwrap()
                .order,
            0
        );
        assert!(!move_playlist_step(&mut library, &first, -1).unwrap());
        assert!(move_playlist_step(&mut library, &second, -1).unwrap());
        assert_eq!(
            library
                .playlists
                .iter()
                .find(|playlist| playlist.id == second)
                .unwrap()
                .order,
            0
        );

        rename_playlist_folder(&mut library, &folder, "Favorites").unwrap();
        assert!(set_playlist_folder_expanded(&mut library, &folder, false).unwrap());
        assert!(!set_playlist_folder_expanded(&mut library, &folder, false).unwrap());
        assert!(move_playlist_folder_step(&mut library, &other_folder, -1).unwrap());
        let mut folder_order: Vec<_> = library.folders.iter().collect();
        folder_order.sort_by_key(|folder| folder.order);
        assert_eq!(folder_order[0].id, other_folder);

        delete_playlist_folder(&mut library, &folder).unwrap();
        assert!(library.folders.iter().all(|item| item.id != folder));
        assert_eq!(
            library
                .playlists
                .iter()
                .find(|playlist| playlist.id == root_playlist)
                .unwrap()
                .folder_id,
            None
        );
        let mut root_order: Vec<_> = library
            .playlists
            .iter()
            .filter(|playlist| playlist.folder_id.is_none())
            .map(|playlist| (playlist.name.as_str(), playlist.order))
            .collect();
        root_order.sort_by_key(|playlist| playlist.1);
        assert_eq!(root_order, vec![("Root", 0), ("Second", 1), ("First", 2)]);
    }

    #[test]
    fn playlist_moods_validate_values_and_preserve_unknown_python_tags() {
        let mut library = PlaylistLibrary {
            playlists: vec![CustomPlaylist {
                id: "playlist".to_owned(),
                moods: vec!["Legacy mood".to_owned(), "Flow".to_owned()],
                ..Default::default()
            }],
            ..Default::default()
        };
        set_custom_playlist_moods(&mut library, "playlist", &["Focus".to_owned()]).unwrap();
        assert_eq!(
            library.playlists[0].moods,
            vec!["Legacy mood".to_owned(), "Focus".to_owned()]
        );
        assert!(
            set_custom_playlist_moods(&mut library, "playlist", &["Unknown".to_owned()]).is_err()
        );
        assert_eq!(
            library.playlists[0].moods,
            vec!["Legacy mood".to_owned(), "Focus".to_owned()]
        );
    }

    #[test]
    fn mood_mix_selects_tagged_playlists_and_orders_flow_tracks_first() {
        let library = PlaylistLibrary {
            playlists: vec![
                CustomPlaylist {
                    id: "flow".to_owned(),
                    moods: vec!["Flow".to_owned()],
                    tracks: vec![
                        Track {
                            title: "Anchor".to_owned(),
                            bpm: Some(100.0),
                            ..Default::default()
                        },
                        Track {
                            title: "Far".to_owned(),
                            bpm: Some(150.0),
                            ..Default::default()
                        },
                        Track {
                            title: "Near".to_owned(),
                            bpm: Some(104.0),
                            ..Default::default()
                        },
                        Track {
                            title: "No BPM".to_owned(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                CustomPlaylist {
                    id: "focus".to_owned(),
                    moods: vec!["Focus".to_owned()],
                    tracks: vec![Track {
                        title: "Excluded".to_owned(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mix = generate_mood_mix(&library, "Flow");
        let titles: Vec<_> = mix.iter().map(|track| track.title.as_str()).collect();
        assert_eq!(titles, vec!["Anchor", "Near", "Far", "No BPM"]);
        assert!(generate_mood_mix(&library, "Unknown").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn favorite_path_comparison_is_case_insensitive_on_windows() {
        let folder = temporary_folder();
        let track = Track {
            path: folder.join("Song.mp3").to_string_lossy().into_owned(),
            ..Default::default()
        };
        let mut library = PlaylistLibrary::default();
        toggle_favorite(&mut library, &track).unwrap();

        assert!(is_favorite_path(&library, &track.path.to_uppercase()).unwrap());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn playlist_navigation_starts_at_first_track_and_does_not_wrap() {
        assert_eq!(next_playlist_index(None, None, 2), Some(0));
        assert_eq!(next_playlist_index(None, Some(0), 2), Some(1));
        assert_eq!(next_playlist_index(Some(1), None, 2), None);
        assert_eq!(previous_playlist_index(Some(0), None), None);
        assert_eq!(previous_playlist_index(None, Some(1)), Some(0));
    }

    #[test]
    fn playback_modes_restore_independently_and_round_trip_python_values() {
        let session = solarsound::domain::SessionState {
            play_mode: "RANDOM".to_owned(),
            loop_mode: "LOOP_ONE".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            playback_modes(&session),
            (PlaybackOrder::Random, LoopMode::One)
        );
        assert_eq!(
            play_mode_value(PlaybackOrder::Random, LoopMode::One),
            "RANDOM"
        );
        assert_eq!(loop_mode_value(LoopMode::One), "LOOP_ONE");
        assert_eq!(
            playback_modes(&solarsound::domain::SessionState::default()),
            (PlaybackOrder::Sequential, LoopMode::Off)
        );
    }

    #[test]
    fn loop_mode_cycles_off_all_one_and_back_off() {
        assert_eq!(next_loop_mode(LoopMode::Off), LoopMode::All);
        assert_eq!(next_loop_mode(LoopMode::All), LoopMode::One);
        assert_eq!(next_loop_mode(LoopMode::One), LoopMode::Off);
    }

    #[test]
    fn loop_and_random_navigation_obey_end_and_wrap_rules() {
        let order = [2, 0, 1];
        assert_eq!(
            next_playback_index(
                Some(1),
                None,
                2,
                PlaybackOrder::Sequential,
                LoopMode::Off,
                &[],
                None
            ),
            None
        );
        assert_eq!(
            next_playback_index(
                Some(1),
                None,
                2,
                PlaybackOrder::Sequential,
                LoopMode::All,
                &[],
                None
            ),
            Some(0)
        );
        assert_eq!(
            next_playback_index(
                Some(0),
                None,
                3,
                PlaybackOrder::Random,
                LoopMode::Off,
                &order,
                Some(1)
            ),
            Some(1)
        );
        assert_eq!(
            next_playback_index(
                Some(1),
                None,
                3,
                PlaybackOrder::Random,
                LoopMode::Off,
                &order,
                Some(2)
            ),
            None
        );
        assert_eq!(
            next_playback_index(
                Some(1),
                None,
                3,
                PlaybackOrder::Random,
                LoopMode::All,
                &order,
                Some(2)
            ),
            Some(2)
        );
        assert_eq!(
            next_playback_index(
                Some(1),
                None,
                3,
                PlaybackOrder::Random,
                LoopMode::One,
                &order,
                Some(2)
            ),
            Some(1)
        );
        assert_eq!(
            previous_playback_index(
                Some(0),
                None,
                3,
                PlaybackOrder::Random,
                LoopMode::Off,
                &order,
                Some(1)
            ),
            Some(2)
        );
        assert_eq!(
            previous_playback_index(
                Some(2),
                None,
                3,
                PlaybackOrder::Random,
                LoopMode::All,
                &order,
                Some(0)
            ),
            Some(1)
        );
    }

    #[test]
    fn shuffle_order_is_a_permutation_of_the_queue() {
        let mut order = shuffled_indices(8);
        order.sort_unstable();
        assert_eq!(order, (0..8).collect::<Vec<_>>());
        assert!(shuffled_indices(0).is_empty());
    }

    #[test]
    fn queue_reordering_keeps_selection_and_playing_track_attached_to_their_items() {
        let mut queue = vec!["a", "b", "c", "d"];
        assert!(move_item(&mut queue, 1, 3));
        assert_eq!(queue, ["a", "c", "d", "b"]);
        assert!(!move_item(&mut queue, 0, 0));
        let queue_len = queue.len();
        assert!(!move_item(&mut queue, 0, queue_len));

        assert_eq!(moved_index(1, 1, 3), 3);
        assert_eq!(moved_index(2, 1, 3), 1);
        assert_eq!(moved_index(3, 1, 3), 2);
        assert_eq!(moved_index(2, 3, 1), 3);
        assert_eq!(moved_index(1, 3, 1), 2);
        assert_eq!(moved_index(3, 3, 1), 1);
        assert_eq!(moved_index(0, 1, 3), 0);
    }

    #[test]
    fn elapsed_time_formats_minutes_and_hours() {
        assert_eq!(format_duration(Duration::from_secs(125)), "02:05");
        assert_eq!(format_duration(Duration::from_secs(3_661)), "01:01:01");
    }

    #[test]
    fn playback_progress_handles_unknown_zero_and_completed_durations() {
        assert_eq!(playback_progress(Duration::from_secs(5), None), 0.0);
        assert_eq!(
            playback_progress(Duration::from_secs(5), Some(Duration::ZERO)),
            0.0
        );
        assert_eq!(
            playback_progress(Duration::from_secs(5), Some(Duration::from_secs(20))),
            0.25
        );
        assert_eq!(
            playback_progress(Duration::from_secs(25), Some(Duration::from_secs(20))),
            1.0
        );
    }

    #[test]
    fn resumes_saved_position_only_when_enabled_and_track_is_selected() {
        let mut session = solarsound::domain::SessionState {
            resume_position_on_startup: true,
            player_position: 12.5,
            ..Default::default()
        };
        assert_eq!(
            startup_resume_position(&session, true).unwrap(),
            Some(Duration::from_millis(12_500))
        );
        assert_eq!(startup_resume_position(&session, false).unwrap(), None);

        session.resume_position_on_startup = false;
        assert_eq!(startup_resume_position(&session, true).unwrap(), None);
    }

    #[test]
    fn rejects_invalid_saved_resume_positions() {
        for player_position in [-1.0, f64::MAX] {
            let session = solarsound::domain::SessionState {
                resume_position_on_startup: true,
                player_position,
                ..Default::default()
            };
            assert!(startup_resume_position(&session, true).is_err());
        }
    }

    #[test]
    fn playback_labels_are_localized() {
        assert_eq!(playback_state_label(PlaybackState::Playing), "Lecture");
        assert_eq!(playback_state_label(PlaybackState::Paused), "En pause");
    }

    #[test]
    fn volume_values_round_trip_the_python_slider_range() {
        assert_eq!(python_volume_to_gain(0), 0.0);
        assert!((python_volume_to_gain(50) - 0.001).abs() < 0.00001);
        assert_eq!(python_volume_to_gain(100), 1.0);
        assert_eq!(python_volume_to_gain(125), 1.25);
        for value in 0..=125 {
            assert_eq!(gain_to_python_volume(python_volume_to_gain(value)), value);
        }
        assert_eq!(gain_to_python_volume(f32::NAN), 0);
    }
}

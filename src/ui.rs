use std::collections::hash_map::RandomState;
use tracks::TrackMetadataLoader;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;
use solarsound::audio::{analyze_timeline_levels, SpatialConfig, TimelineAnalysis};
use solarsound::cd;
use solarsound::cd_metadata::{fetch_cover_art, fetch_release_by_toc, CdRelease};
use solarsound::domain::{CustomPlaylist, PlaylistFolder, PlaylistLibrary, SessionState, Track};
use solarsound::metadata::CoverArtThumbnail;
use solarsound::metadata::{decode_cover_art_thumbnail, read_audio_metadata, AudioMetadata};
use solarsound::paths;
use solarsound::persistence::{save_playlists, AppPersistence, LoadedAppState};
use solarsound::player::{PlaybackState, PlayerController, PlayerEvent};
use solarsound::spectrum::{SpectrumAnalyzer, WINDOW_SIZE};

mod karaoke;
mod lyrics;
mod panels;
mod playlists;
mod preview;
mod settings;
mod tracks;
mod style;
mod video;

// ── Palette du thème ──────────────────────────────────────────────────────
// Les couleurs se changent à chaud (Paramètres > Couleurs) : ce sont donc des
// fonctions qui lisent la palette courante, pas des constantes.

/// Palette par défaut, dans l'ordre de `settings::COLOR_ROWS` : fond principal,
/// fond secondaire, fond des listes, accent, accent foncé, texte, texte
/// secondaire, texte atténué, bordures, bordures visibles, surbrillance, fond
/// des boutons.
const DEFAULT_PALETTE: [[u8; 3]; 12] = [
    [15, 13, 10],
    [30, 26, 18],
    [12, 10, 7],
    [245, 166, 35],
    [196, 125, 10],
    [232, 213, 160],
    [160, 128, 96],
    [90, 74, 40],
    [42, 36, 22],
    [61, 52, 32],
    [42, 32, 8],
    [30, 26, 18],
];

const fn pack_color(color: [u8; 3]) -> u32 {
    ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32
}

static PALETTE: [AtomicU32; 12] = [
    AtomicU32::new(pack_color(DEFAULT_PALETTE[0])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[1])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[2])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[3])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[4])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[5])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[6])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[7])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[8])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[9])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[10])),
    AtomicU32::new(pack_color(DEFAULT_PALETTE[11])),
];

fn palette_rgb(index: usize) -> [u8; 3] {
    let packed = PALETTE[index].load(Ordering::Relaxed);
    [(packed >> 16) as u8, (packed >> 8) as u8, packed as u8]
}

fn palette_color(index: usize) -> egui::Color32 {
    let [red, green, blue] = palette_rgb(index);
    egui::Color32::from_rgb(red, green, blue)
}

fn current_palette() -> [[u8; 3]; 12] {
    std::array::from_fn(palette_rgb)
}

fn set_palette(colors: &[[u8; 3]; 12]) {
    for (slot, color) in PALETTE.iter().zip(colors) {
        slot.store(pack_color(*color), Ordering::Relaxed);
    }
}

fn bg() -> egui::Color32 {
    palette_color(0)
}
fn bg_secondary() -> egui::Color32 {
    palette_color(1)
}
fn bg_list() -> egui::Color32 {
    palette_color(2)
}
fn accent() -> egui::Color32 {
    palette_color(3)
}
fn accent_dark() -> egui::Color32 {
    palette_color(4)
}
fn text_primary() -> egui::Color32 {
    palette_color(5)
}
fn text_secondary() -> egui::Color32 {
    palette_color(6)
}
fn text_muted() -> egui::Color32 {
    palette_color(7)
}
fn border() -> egui::Color32 {
    palette_color(8)
}
fn border_bright() -> egui::Color32 {
    palette_color(9)
}
fn highlight_bg() -> egui::Color32 {
    palette_color(10)
}
fn btn_bg() -> egui::Color32 {
    palette_color(11)
}

/// Survol du bouton de lecture : l'accent éclairci (`accent.lighter(115)` côté
/// Qt). Avec l'accent par défaut on garde la valeur exacte de la version Python.
fn accent_hover() -> egui::Color32 {
    let [red, green, blue] = palette_rgb(3);
    if [red, green, blue] == DEFAULT_PALETTE[3] {
        return egui::Color32::from_rgb(255, 190, 77);
    }
    let lighten = |channel: u8| (f32::from(channel) + (255.0 - f32::from(channel)) * 0.3) as u8;
    egui::Color32::from_rgb(lighten(red), lighten(green), lighten(blue))
}

const MAX_VOLUME_GAIN: f32 = 1.25;
const TABS: [(&str, &str, &[u8]); 9] = [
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
    // Ajouté à la fin : les numéros d'onglet déjà enregistrés restent valables.
    (
        "Paroles",
        "paroles.svg",
        include_bytes!("../assets/icons/paroles.svg"),
    ),
];
const AUDIO_EXTENSIONS: [&str; 6] = ["wav", "aiff", "aif", "flac", "mp3", "ogg"];
/// Nombre de segments d'intensité calculés par piste (comme la version Python).
const TIMELINE_LEVEL_COUNT: usize = 240;
/// Nombre maximal de pistes dont l'analyse est gardée en mémoire.
const TIMELINE_CACHE_LIMIT: usize = 64;

/// Analyse d'intensité en cours pour la piste jouée.
struct TimelineJob {
    path: PathBuf,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<TimelineEvent>,
}

/// Résultat de la recherche en ligne des métadonnées d'un CD.
struct CdMetadataEvent {
    drive: char,
    first_track: u8,
    release: Option<CdRelease>,
    cover: Option<CoverArtThumbnail>,
}

/// Message envoyé par le thread d'analyse d'intensité.
enum TimelineEvent {
    /// Niveaux déjà calculés (les segments pas encore atteints valent 0).
    Partial(Vec<f32>),
    Done(Result<TimelineAnalysis, String>),
}
const VIDEO_EXTENSIONS: [&str; 12] = [
    "mp4", "mkv", "avi", "mov", "wmv", "m4v", "flv", "webm", "ts", "m2ts", "mpg", "mpeg",
];

const MEDIA_EXTENSIONS: [&str; 18] = [
    "wav", "aiff", "aif", "flac", "mp3", "ogg",  // audio
    "mp4", "mkv", "avi", "mov", "wmv", "m4v", "flv", "webm", "ts", "m2ts", "mpg", "mpeg",  // vidéo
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

#[derive(Clone, Debug, Default)]
struct TrackDisplayMetadata {
    title: String,
    artist: String,
    album: String,
    duration: Option<Duration>,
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
    PlayPlaylist(String),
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
    if cd::is_cd_path(path) {
        return MediaKind::Audio;
    }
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
        unsupported: 0,
    };
    for track in tracks {
        let path = PathBuf::from(&track.path);
        if !path.is_file() {
            availability.missing += 1;
            continue;
        }
        match classify_media_file(&path) {
            MediaKind::Audio | MediaKind::Video => availability.paths.push(path),
            MediaKind::Unsupported => availability.unsupported += 1,
        }
    }
    availability
}

fn read_track_from_audio_file(path: &Path) -> io::Result<Track> {
    if classify_media_file(path) == MediaKind::Video {
        // Pas de tags à lire : le titre est le nom du fichier.
        let path_string = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "chemin de piste non représentable",
            )
        })?;
        return Ok(Track {
            path: path_string.to_owned(),
            title: path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
            file_size: Some(std::fs::metadata(path)?.len()),
            ..Default::default()
        });
    }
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

/// Nom court d'une piste de la file : nom du fichier, ou « Piste 03 (D:) » pour un CD.
fn path_display_name(path: &Path) -> String {
    if let Some(label) = cd::cd_track_label(path) {
        return label;
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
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
        .filter(|playlist| playlist.folder_id.as_deref() == folder_id && playlist.id != playlist_id)
        // Le plus grand rang + 1, et non le nombre d'éléments : après un
        // départ, les rangs ont des « trous » et deux éléments auraient le même.
        .map(|playlist| playlist.order + 1)
        .max()
        .unwrap_or(0);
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaylistLoadMode {
    Replace,
    Append,
}

pub struct SolarSoundApp {
    player: PlayerController,
    playlist: Vec<PathBuf>,
    track_metadata_loader: TrackMetadataLoader,
    track_metadata: HashMap<PathBuf, Result<CachedTrackMetadata, String>>,
    pending_track_metadata: HashSet<PathBuf>,
    /// Une texture par pochette différente, partagée entre les pistes.
    cover_textures: HashMap<u64, egui::TextureHandle>,
    /// Intensité de la piste en cours (barre de progression « intensité »).
    timeline_levels: Vec<f32>,
    timeline_cache: HashMap<PathBuf, TimelineAnalysis>,
    timeline_job: Option<TimelineJob>,
    /// Durée mesurée par l'analyse, quand le fichier n'en annonce pas.
    measured_duration: Option<Duration>,
    /// Lecteurs de CD proposés quand il y en a plusieurs.
    cd_picker: Option<Vec<char>>,
    /// Piste de CD en cours : son intensité vient des secteurs déjà lus.
    cd_levels_track: Option<(char, u8)>,
    /// Dernière configuration 5.1 envoyée au moteur (voir `sync_spatial_config`).
    last_spatial_sent: Option<SpatialConfig>,
    /// Recherche en ligne (MusicBrainz / CUETools) des métadonnées du CD ajouté.
    cd_metadata_events: Option<Receiver<CdMetadataEvent>>,
    /// Vidéo en cours (onglet Vidéo) et réglages de lecture associés.
    video: Option<video::VideoSession>,
    video_speed: f32,
    video_fullscreen: bool,
    video_controls_until: Instant,
    video_seek_drag: Option<f32>,
    last_cd_levels_refresh: Instant,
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
    animation_phase: f32,
    visual_levels: Vec<f32>,
    spectrum: SpectrumAnalyzer,
    spectrum_samples: Vec<f32>,
    visual_updated: Option<Instant>,
    mode_indicator_override: Option<String>,
    panels: panels::PanelState,
    settings: settings::SettingsUi,
    /// Polices actuellement installées dans egui (voir `sync_theme`).
    applied_fonts: style::FontSettings,
    playlists_ui: playlists::PlaylistsUi,
    lyrics: lyrics::LyricsUi,
    karaoke: karaoke::Karaoke,
    preview: preview::Preview,
    /// Emplacement de la liste de résultats, pour la garder ouverte au clic.
    search_popup: Option<egui::Rect>,
    window_title: String,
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

/// Nombre de bandes de l'animation solaire (`N_BANDS` côté Python).
const VISUAL_BANDS: usize = 100;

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
        let font_settings = style::FontSettings::from_session(&bootstrap.session.font_cfg);
        let session_for_theme = bootstrap.session.clone();
        set_palette(&settings::colors_from_session(&session_for_theme.colors));
        style::install_fonts(&context.egui_ctx, &font_settings);
        style::apply_theme(&context.egui_ctx, &font_settings);
        egui_extras::install_image_loaders(&context.egui_ctx);

        let (playback_order, loop_mode) = playback_modes(&bootstrap.session);
        let player = PlayerController::new()?;
        let track_metadata_loader = TrackMetadataLoader::new(
            solarsound::paths::user_data_dir()
                .ok()
                .map(|dir| dir.join("metadata_cache")),
        )?;
        let volume = python_volume_to_gain(bootstrap.session.volume);
        let spatial_config = SpatialConfig::from_session_json(&bootstrap.session.spatial_config);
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
        let playlists_ui = playlists::PlaylistsUi::new(&session.playlist_view_mode);

        let mut app = Self {
            player,
            playlist,
            track_metadata_loader,
            track_metadata: HashMap::new(),
            cover_textures: HashMap::new(),
            pending_track_metadata: HashSet::new(),
            timeline_levels: Vec::new(),
            timeline_cache: HashMap::new(),
            timeline_job: None,
            measured_duration: None,
            cd_picker: None,
            cd_levels_track: None,
            last_spatial_sent: None,
            cd_metadata_events: None,
            video: None,
            video_speed: 1.0,
            video_fullscreen: false,
            video_controls_until: Instant::now(),
            video_seek_drag: None,
            last_cd_levels_refresh: Instant::now(),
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
            animation_phase: 0.0,
            visual_levels: Vec::new(),
            spectrum: SpectrumAnalyzer::new(VISUAL_BANDS),
            spectrum_samples: vec![0.0; WINDOW_SIZE],
            visual_updated: None,
            mode_indicator_override: None,
            panels: panels::PanelState::with_spatial(&spatial_config),
            settings: settings::SettingsUi::from_session(&session_for_theme),
            applied_fonts: font_settings.clone(),
            playlists_ui,
            lyrics: lyrics::LyricsUi::default(),
            karaoke: karaoke::Karaoke::new(&session_for_theme.karaoke_config),
            preview: preview::Preview::default(),
            search_popup: None,
            window_title: String::new(),
        };
        app.request_track_metadata(app.playlist.clone());
        if app.playback_order == PlaybackOrder::Random {
            app.rebuild_shuffle_order(app.current_index.or(app.selected_index));
        }
        if !app.library_folders.is_empty() {
            app.start_library_index_scan();
        }
        // Lancé par le démarrage de Windows : on joue ce que l'utilisateur a choisi.
        if solarsound::startup::launched_at_startup(std::env::args()) {
            app.start_configured_playback();
        }
        Ok(app)
    }

    /// Lecture automatique choisie dans Paramètres > Démarrage (humeur,
    /// playlist, dossier de playlists ou dossier complet). Réservée au
    /// lancement par Windows et à l'option « Lancer SolarSound au démarrage ».
    fn start_configured_playback(&mut self) {
        if !self.session.startup_enabled {
            return;
        }
        let value = self.session.startup_value.clone();
        if value.is_empty() {
            return;
        }
        match self.session.startup_mode.as_str() {
            "mood" => self.play_mood_mix(&value),
            "playlist" => self.load_custom_playlist(&value),
            "playlist_folder" => {
                let tracks: Vec<Track> = self
                    .custom_playlists
                    .playlists
                    .iter()
                    .filter(|playlist| playlist.folder_id.as_deref() == Some(value.as_str()))
                    .flat_map(|playlist| playlist.tracks.iter().cloned())
                    .collect();
                if !tracks.is_empty() {
                    self.play_track_collection(&tracks, "Dossier de playlists");
                }
            }
            "filesystem_folder" => {
                let folder = PathBuf::from(&value);
                if folder.is_dir() {
                    self.start_folder_scan(folder);
                }
            }
            _ => {}
        }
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
        self.toggle_favorite_path(path);
    }

    fn toggle_favorite_path(&mut self, path: PathBuf) {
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
                    if matches!(state, PlaybackState::Stopped | PlaybackState::Finished) {
                        self.video_playback_ended();
                    }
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
                    // Vidéo : position dans le film (le moteur audio avance en temps réel).
                    let position = self.video_media_position(position);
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
                Ok(PlayerEvent::Duration(duration)) => {
                    self.duration = duration.or(self.measured_duration);
                }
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
                    let pending = matches!(&event.result, Ok(loaded) if loaded.cover_pending);
                    if !pending {
                        self.pending_track_metadata.remove(&event.path);
                    }
                    let textures = &mut self.cover_textures;
                    let result = event.result.map(|loaded| {
                        let cover = loaded.cover_key.zip(loaded.cover_thumbnail).map(
                            |(key, thumbnail)| {
                                textures
                                    .entry(key)
                                    .or_insert_with(|| {
                                        context.load_texture(
                                            format!("track-cover-{key}"),
                                            egui::ColorImage::from_rgba_unmultiplied(
                                                thumbnail.size,
                                                &thumbnail.rgba,
                                            ),
                                            egui::TextureOptions::LINEAR,
                                        )
                                    })
                                    .clone()
                            },
                        );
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
            .add_filter("Fichiers multimédia", &MEDIA_EXTENSIONS)
            .add_filter("Fichiers audio", &AUDIO_EXTENSIONS)
            .add_filter("Fichiers vidéo", &VIDEO_EXTENSIONS)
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
        let is_video = match classify_media_file(&path) {
            MediaKind::Audio => false,
            MediaKind::Video => true,
            MediaKind::Unsupported => {
                self.error_message = Some("format non pris en charge".to_owned());
                return;
            }
        };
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
        if is_video {
            if let Err(message) = self.begin_video(&path, start_position) {
                self.playback_state = PlaybackState::Stopped;
                self.error_message = Some(message);
                return;
            }
        } else {
            self.video = None;
        }
        match self.player.play_file_at(path.clone(), start_position) {
            Ok(()) => self.start_timeline_analysis(path),
            Err(error) => {
                self.playback_state = PlaybackState::Stopped;
                self.error_message = Some(format!(
                    "impossible d’envoyer la commande de lecture : {error}"
                ));
            }
        }
    }

    /// Lance (ou relit depuis le cache) l'analyse d'intensité de la piste jouée.
    fn start_timeline_analysis(&mut self, path: PathBuf) {
        if let Some(job) = self.timeline_job.take() {
            job.cancel.store(true, Ordering::Release);
        }
        if solarsound::video::is_video_path(&path) {
            // Pas d'analyse d'intensité pour une vidéo (ffmpeg décoderait tout le
            // film) ; la durée vient de la sonde ffmpeg.
            self.timeline_levels.clear();
            self.cd_levels_track = None;
            return;
        }
        self.measured_duration = None;
        self.cd_levels_track = cd::parse_cd_path(&path);
        if self.cd_levels_track.is_some() {
            // CD : lecture directe, pas d'analyse préalable (elle ferait tourner
            // le disque à pleine vitesse). La barre se remplit pendant l'écoute.
            self.timeline_levels.clear();
            self.last_cd_levels_refresh = Instant::now() - Duration::from_secs(1);
            return;
        }
        if let Some(cached) = self.timeline_cache.get(&path).cloned() {
            self.timeline_levels = cached.levels;
            self.apply_measured_duration(cached.duration);
            return;
        }
        self.timeline_levels.clear();
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let worker_path = path.clone();
        let worker_cancel = Arc::clone(&cancel);
        let spawned = thread::Builder::new()
            .name("solarsound-timeline-levels".to_owned())
            .spawn(move || {
                let partial_sender = sender.clone();
                let result = analyze_timeline_levels(
                    &worker_path,
                    TIMELINE_LEVEL_COUNT,
                    &worker_cancel,
                    |levels| {
                        let _ = partial_sender.send(TimelineEvent::Partial(levels.to_vec()));
                    },
                )
                .map_err(|error| error.to_string());
                let _ = sender.send(TimelineEvent::Done(result));
            });
        match spawned {
            Ok(_) => {
                self.timeline_job = Some(TimelineJob {
                    path,
                    cancel,
                    receiver,
                });
            }
            Err(error) => {
                self.error_message = Some(format!(
                    "impossible de démarrer l’analyse d’intensité : {error}"
                ));
            }
        }
    }

    /// Récupère les niveaux d'intensité (analyse du fichier en cours ou CD).
    fn poll_timeline_analysis(&mut self, context: &egui::Context) {
        if let Some((drive, track)) = self.cd_levels_track {
            if self.last_cd_levels_refresh.elapsed() >= Duration::from_millis(250) {
                self.last_cd_levels_refresh = Instant::now();
                self.timeline_levels = cd::cd_levels(drive, track, TIMELINE_LEVEL_COUNT);
            }
            return;
        }
        // Plusieurs messages peuvent être arrivés : on garde le plus récent.
        loop {
            let Some(job) = &self.timeline_job else {
                return;
            };
            match job.receiver.try_recv() {
                Ok(TimelineEvent::Partial(levels)) => self.timeline_levels = levels,
                Ok(TimelineEvent::Done(result)) => {
                    let Some(job) = self.timeline_job.take() else {
                        return;
                    };
                    match result {
                        Ok(analysis) => {
                            if self.timeline_cache.len() >= TIMELINE_CACHE_LIMIT {
                                self.timeline_cache.clear();
                            }
                            self.timeline_cache
                                .insert(job.path.clone(), analysis.clone());
                            self.timeline_levels = analysis.levels;
                            self.apply_measured_duration(analysis.duration);
                        }
                        // La lecture continue : seule la forme d'onde manque.
                        Err(error) => {
                            self.error_message =
                                Some(format!("analyse d’intensité impossible : {error}"));
                        }
                    }
                    return;
                }
                Err(TryRecvError::Empty) => {
                    context.request_repaint_after(Duration::from_millis(250));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.timeline_job = None;
                    self.error_message =
                        Some("l’analyse d’intensité s’est arrêtée de façon inattendue".to_owned());
                    return;
                }
            }
        }
    }

    /// Mémorise la durée mesurée et l'utilise si le fichier n'en annonçait pas
    /// (sans durée connue, la barre de lecture ne peut pas faire de seek).
    fn apply_measured_duration(&mut self, measured: Duration) {
        self.measured_duration = Some(measured);
        if self.duration.map_or(true, |duration| duration.is_zero()) {
            self.duration = Some(measured);
        }
    }

    /// Garde le moteur audio aligné sur les onglets 5.1 et Rotation : dès que
    /// la configuration affichée change (curseur, case à cocher…), elle est
    /// envoyée au lecteur et enregistrée dans la session. Au premier passage,
    /// elle applique la configuration restaurée au démarrage.
    fn sync_spatial_config(&mut self) {
        let config = self.panels.spatial_config();
        if self.last_spatial_sent.as_ref() == Some(&config) {
            return;
        }
        let first_sync = self.last_spatial_sent.is_none();
        self.last_spatial_sent = Some(config.clone());
        self.session.spatial_config = config.to_session_json();
        if !first_sync {
            self.mark_session_dirty();
        }
        if let Err(error) = self.player.set_spatial_config(config) {
            self.error_message = Some(format!(
                "impossible d’envoyer la configuration 5.1 au lecteur : {error}"
            ));
        }
    }

    fn open_cd_dialog(&mut self) {
        self.error_message = None;
        let drives = cd::cd_drives();
        match drives.as_slice() {
            [] => self.error_message = Some("aucun lecteur de CD détecté".to_owned()),
            [drive] => self.add_cd_tracks(*drive),
            _ => self.cd_picker = Some(drives),
        }
    }

    /// Ajoute toutes les pistes audio du CD inséré dans `drive` à la file.
    fn add_cd_tracks(&mut self, drive: char) {
        let tracks = match cd::list_audio_tracks(drive) {
            Ok(tracks) if tracks.is_empty() => {
                self.error_message = Some(format!("aucune piste audio sur le CD ({drive}:)"));
                return;
            }
            Ok(tracks) => tracks,
            Err(error) => {
                self.error_message = Some(format!("impossible de lire le CD ({drive}:) : {error}"));
                return;
            }
        };
        let mut paths = Vec::with_capacity(tracks.len());
        for track in &tracks {
            let path = PathBuf::from(cd::make_cd_uri(drive, track.number));
            // Pas de tags sur un CD : titre, album et durée viennent du disque.
            self.track_metadata.insert(
                path.clone(),
                Ok(CachedTrackMetadata {
                    display: TrackDisplayMetadata {
                        title: format!("Piste {:02}", track.number),
                        artist: String::new(),
                        album: format!("CD audio ({drive}:)"),
                        duration: Some(track.duration),
                    },
                    cover: None,
                    cover_error: None,
                }),
            );
            paths.push(path);
        }
        self.start_cd_metadata_lookup(drive);
        let first_new = self.playlist.len();
        self.add_files(paths);
        // Comme un lecteur de CD : la lecture démarre sur la première piste.
        if self.playlist.len() > first_new {
            self.play_index(first_new);
        }
    }

    /// Cherche en ligne titres, artiste, album et pochette du CD (sans bloquer
    /// l'interface) ; le résultat est appliqué par `poll_cd_metadata`.
    fn start_cd_metadata_lookup(&mut self, drive: char) {
        let Ok(toc) = cd::read_cd_toc(drive) else {
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("solarsound-cd-metadata".to_owned())
            .spawn(move || {
                let release = fetch_release_by_toc(&toc);
                let cover = release
                    .as_ref()
                    .and_then(|release| release.mbid.as_deref())
                    .and_then(fetch_cover_art)
                    .and_then(|bytes| decode_cover_art_thumbnail(&bytes).ok());
                let _ = sender.send(CdMetadataEvent {
                    drive,
                    first_track: toc.first_track,
                    release,
                    cover,
                });
            });
        if spawned.is_ok() {
            self.cd_metadata_events = Some(receiver);
        }
    }

    /// Applique aux pistes du CD les métadonnées trouvées en ligne.
    fn poll_cd_metadata(&mut self, context: &egui::Context) {
        let Some(receiver) = &self.cd_metadata_events else {
            return;
        };
        let event = match receiver.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Empty) => {
                context.request_repaint_after(Duration::from_millis(500));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.cd_metadata_events = None;
                return;
            }
        };
        self.cd_metadata_events = None;
        let Some(release) = event.release else {
            return; // disque inconnu : les pistes gardent « Piste NN »
        };
        let cover = event.cover.map(|thumbnail| {
            context.load_texture(
                format!("cd-cover-{}", event.drive),
                egui::ColorImage::from_rgba_unmultiplied(thumbnail.size, &thumbnail.rgba),
                egui::TextureOptions::LINEAR,
            )
        });
        let album = if release.album.is_empty() {
            format!("CD audio ({}:)", event.drive)
        } else {
            release.album.clone()
        };
        for path in &self.playlist {
            let Some((drive, track)) = cd::parse_cd_path(path) else {
                continue;
            };
            if drive != event.drive || track < event.first_track {
                continue;
            }
            let Some(Ok(metadata)) = self.track_metadata.get_mut(path) else {
                continue;
            };
            let index = usize::from(track - event.first_track);
            if let Some(title) = release.tracks.get(index).filter(|title| !title.is_empty()) {
                metadata.display.title = title.clone();
            }
            metadata.display.artist = release.artist.clone();
            metadata.display.album = album.clone();
            if cover.is_some() {
                metadata.cover = cover.clone();
            }
        }
        self.invalidate_search_results();
    }

    fn draw_cd_picker(&mut self, context: &egui::Context) {
        let Some(drives) = self.cd_picker.clone() else {
            return;
        };
        let mut chosen = None;
        let mut open = true;
        egui::Window::new("Choisir un lecteur de CD")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(context, |ui| {
                for drive in &drives {
                    if ui.button(format!("Lecteur {drive}:")).clicked() {
                        chosen = Some(*drive);
                    }
                }
            });
        if let Some(drive) = chosen {
            self.cd_picker = None;
            self.add_cd_tracks(drive);
        } else if !open {
            self.cd_picker = None;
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
        self.video_playback_ended();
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
        self.mode_indicator_override = None;
        self.mark_session_dirty();
    }

    fn toggle_loop_mode(&mut self) {
        self.loop_mode = next_loop_mode(self.loop_mode);
        self.mode_indicator_override = None;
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
            .unwrap_or_else(|| path_display_name(path))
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
            self.search_popup = None;
            return;
        }

        let covers = self.search_covers(ctx);
        let mut selected_action = None;
        let results = &self.search_results_cache;
        let mut hover = None;
        let preview = &self.preview;
        let area = egui::Area::new(egui::Id::new("global-search-results"))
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
                            for (result, cover) in results.iter().zip(&covers) {
                                if active_section != Some(result.section) {
                                    if active_section.is_some() {
                                        ui.separator();
                                    }
                                    ui.label(
                                        egui::RichText::new(result.section)
                                            .strong()
                                            .color(accent()),
                                    );
                                    active_section = Some(result.section);
                                }
                                let label = if result.detail.is_empty() {
                                    result.title.clone()
                                } else {
                                    format!("{}  ·  {}", result.title, result.detail)
                                };
                                let track = match &result.action {
                                    SearchAction::PlayTrack(track) => Some(track),
                                    _ => None,
                                };
                                ui.horizontal(|ui| {
                                    let side = egui::vec2(32.0, 32.0);
                                    let (art, art_response) =
                                        ui.allocate_exact_size(side, egui::Sense::click());
                                    playlists::paint_cover(ui, art, cover.as_ref());
                                    let response =
                                        art_response.union(ui.selectable_label(false, label));
                                    if response.clicked() {
                                        selected_action = Some(result.action.clone());
                                    }
                                    let Some(track) = track else {
                                        return;
                                    };
                                    if response.hovered() {
                                        hover =
                                            Some((PathBuf::from(&track.path), track.duration));
                                    }
                                    if preview.is_playing(&track.path) {
                                        let (bars, _) = ui.allocate_exact_size(
                                            egui::vec2(18.0, 14.0),
                                            egui::Sense::hover(),
                                        );
                                        preview::paint_bars(ui, bars);
                                    }
                                });
                            }
                        });
                });
            });

        self.search_popup = Some(area.response.rect);
        self.preview.hover_now = hover;
        if let Some(action) = selected_action {
            self.stop_preview(true);
            self.search_popup = None;
            self.activate_search_result(action);
        }
    }

    /// La vignette de chaque résultat, dans l'ordre. Ce qui n'est pas encore
    /// chargé est demandé et apparaîtra ensuite.
    fn search_covers(&mut self, context: &egui::Context) -> Vec<Option<egui::TextureHandle>> {
        let mut missing = Vec::new();
        let mut covers = Vec::new();
        self.playlists_ui.covers.poll(context);
        for result in &self.search_results_cache {
            let tracks = match &result.action {
                SearchAction::PlayTrack(track) => std::slice::from_ref(track),
                SearchAction::PlayCollection { tracks, .. } => tracks.as_slice(),
                SearchAction::PlayPlaylist(id) => {
                    let playlist = self.custom_playlists.playlists.iter().find(|p| &p.id == id);
                    covers.push(playlist.and_then(|p| self.playlists_ui.covers.get(p)));
                    continue;
                }
            };
            let cover = tracks.iter().find_map(|track| {
                match self.track_metadata.get(Path::new(&track.path)) {
                    Some(Ok(metadata)) => metadata.cover.clone(),
                    Some(Err(_)) => None,
                    None => {
                        missing.push(PathBuf::from(&track.path));
                        None
                    }
                }
            });
            covers.push(cover);
        }
        self.request_track_metadata(missing);
        covers
    }

    /// Ajoute les pistes à la playlist générale (sans la remplacer) et lance
    /// la première.
    fn play_in_queue(&mut self, tracks: &[Track], label: &str) {
        let availability = available_playlist_paths(tracks);
        let Some(first) = availability.paths.first().cloned() else {
            self.error_message = Some(format!("aucune piste disponible dans « {label} »"));
            return;
        };
        let new: Vec<PathBuf> = availability
            .paths
            .into_iter()
            .filter(|path| !self.playlist.contains(path))
            .collect();
        self.add_files(new);
        if let Some(index) = self.playlist.iter().position(|item| item == &first) {
            self.selected_tab = 0;
            self.play_index(index);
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
                self.play_in_queue(&tracks, &label);
            }
            SearchAction::PlayPlaylist(id) => {
                let Some(playlist) = self
                    .custom_playlists
                    .playlists
                    .iter()
                    .find(|playlist| playlist.id == id)
                else {
                    self.error_message = Some("la playlist trouvée n’existe plus".to_owned());
                    return;
                };
                let (tracks, name) = (playlist.tracks.clone(), playlist.name.clone());
                self.play_in_queue(&tracks, &name);
            }
        }
        self.search_text.clear();
    }

    fn draw_menu_bar(&mut self, ui: &mut egui::Ui) {
        let mut search_rect = None;
        let mut search_has_focus = false;
        let search_id = egui::Id::new("global-search-field");
        ui.horizontal_centered(|ui| {
            {
                let visuals = &mut ui.style_mut().visuals;
                for widget in [
                    &mut visuals.widgets.inactive,
                    &mut visuals.widgets.noninteractive,
                ] {
                    widget.weak_bg_fill = egui::Color32::TRANSPARENT;
                    widget.bg_fill = egui::Color32::TRANSPARENT;
                    widget.bg_stroke = egui::Stroke::NONE;
                }
                visuals.widgets.hovered.weak_bg_fill = bg_secondary();
                visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
                visuals.widgets.open.weak_bg_fill = bg_secondary();
                visuals.widgets.open.bg_stroke = egui::Stroke::NONE;
                visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, accent());
            }
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding = egui::vec2(12.0, 6.0);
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
                if ui.button("Ouvrir un CD audio").clicked() {
                    self.open_cd_dialog();
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Quitter").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    ui.close_menu();
                }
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
                if ui
                    .add_enabled(self.next_index().is_some(), egui::Button::new("Suivant"))
                    .clicked()
                {
                    self.next_track();
                    ui.close_menu();
                }
                if ui
                    .add_enabled(
                        self.previous_index().is_some(),
                        egui::Button::new("Précédent"),
                    )
                    .clicked()
                {
                    self.previous_track();
                    ui.close_menu();
                }
            });
            ui.menu_button("Affichage", |ui| {
                let mut enabled = self.session.visualizer_enabled;
                if ui.checkbox(&mut enabled, "Animation solaire").changed() {
                    self.session.visualizer_enabled = enabled;
                    self.mark_session_dirty();
                }
            });
            ui.menu_button("À propos", |ui| {
                ui.horizontal(|ui| {
                    let _ = ui.add(svg_image(
                        "icone.svg",
                        include_bytes!("../assets/icons/icone.svg"),
                        24.0,
                        accent(),
                    ));
                    ui.vertical(|ui| {
                        ui.label("SolarSound — lecteur audio 5.1");
                        ui.label("Version Rust");
                    });
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let focused = ui.memory(|memory| memory.has_focus(search_id));
                let frame = egui::Frame::none()
                    .fill(bg_secondary())
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        if focused { accent() } else { border_bright() },
                    ))
                    .rounding(4.0)
                    .inner_margin(egui::Margin::symmetric(8.0, 3.0));
                let inner = frame.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // Dans une disposition droite→gauche : bouton d'effacement,
                    // champ, puis loupe (donc affichée tout à gauche).
                    ui.horizontal(|ui| {
                        if !self.search_text.is_empty()
                            && ui
                                .add(
                                    egui::Button::new("×")
                                        .frame(false)
                                        .min_size(egui::vec2(16.0, 16.0)),
                                )
                                .clicked()
                        {
                            self.search_text.clear();
                        }
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut self.search_text)
                                .id(search_id)
                                .frame(false)
                                .desired_width(210.0)
                                .hint_text("Rechercher pistes, albums, artistes…"),
                        );
                        ui.add(svg_image(
                            "loupe.svg",
                            include_bytes!("../assets/icons/loupe.svg"),
                            16.0,
                            accent(),
                        ));
                        response
                    })
                    .inner
                });
                search_rect = Some(inner.response.rect);
                search_has_focus = inner.inner.has_focus() || focused;
            });
        });
        // Cliquer dans la liste enlève le focus au champ dès l'appui : on la
        // garde tant que la souris est dessus, sinon le clic serait perdu.
        let over_popup = self.search_popup.is_some_and(|popup| {
            ui.ctx()
                .input(|input| input.pointer.latest_pos())
                .is_some_and(|pointer| popup.expand(4.0).contains(pointer))
        });
        let popup = search_rect.filter(|_| {
            (search_has_focus || over_popup) && !self.search_text.trim().is_empty()
        });
        match popup {
            Some(search_rect) => self.draw_search_results(ui.ctx(), search_rect),
            None => self.search_popup = None,
        }
    }

    fn mode_indicator_text(&self) -> String {
        if let Some(text) = &self.mode_indicator_override {
            return text.clone();
        }
        match (self.playback_order, self.loop_mode) {
            (PlaybackOrder::Random, _) => "ALEATOIRE",
            (_, LoopMode::All) => "BOUCLE ALL",
            (_, LoopMode::One) => "BOUCLE 1",
            _ => "SEQUENTIEL",
        }
        .to_owned()
    }

    fn draw_header(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            style::spaced_label(ui, "SOLAR", style::bold_font(26.0), accent(), 4.0);
            style::spaced_label(ui, "SOUND", style::light_font(26.0), text_primary(), 4.0);
            ui.add_space(4.0);
            style::spaced_label(
                ui,
                "LECTEUR 5.1",
                egui::FontId::proportional(10.0),
                text_muted(),
                6.0,
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                style::spaced_label(
                    ui,
                    &self.mode_indicator_text(),
                    egui::FontId::proportional(11.0),
                    text_muted(),
                    2.0,
                );
                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, text_muted());
            });
        });
    }

    fn draw_track_area(&mut self, ui: &mut egui::Ui) {
        let current_path = self
            .current_index
            .or(self.selected_index)
            .and_then(|index| self.playlist.get(index));
        let current_metadata = current_path
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok());
        let current_cover = current_metadata.and_then(|metadata| metadata.cover.clone());
        let current_cover_error =
            current_metadata.and_then(|metadata| metadata.cover_error.clone());
        let current_artist = current_metadata
            .map(|metadata| metadata.display.artist.clone())
            .filter(|artist| !artist.is_empty())
            .unwrap_or_else(|| "—".to_owned());
        let current_album = current_metadata
            .map(|metadata| metadata.display.album.clone())
            .unwrap_or_default();
        let title = self.current_title();

        let row_height = 100.0;
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), row_height),
            egui::Sense::hover(),
        );
        let spacing = 16.0;
        let volume_width = 34.0;
        let remaining = (row.width() - 80.0 - volume_width - spacing * 3.0).max(0.0);
        let info_width = remaining / 3.0;
        let visualizer_width = remaining - info_width;
        let art_rect = egui::Rect::from_min_size(
            egui::pos2(row.left(), row.top() + 10.0),
            egui::vec2(80.0, 80.0),
        );
        let info_rect = egui::Rect::from_min_size(
            egui::pos2(art_rect.right() + spacing, row.top() + 8.0),
            egui::vec2(info_width, row_height - 8.0),
        );
        let visualizer_rect = egui::Rect::from_min_size(
            egui::pos2(info_rect.right() + spacing, row.top() + 5.0),
            egui::vec2(visualizer_width, 90.0),
        );
        let volume_rect = egui::Rect::from_min_size(
            egui::pos2(visualizer_rect.right() + spacing, row.top()),
            egui::vec2(volume_width, row_height),
        );

        // Pochette : cadre 80×80 arrondi.
        ui.painter().rect_filled(art_rect, 6.0, bg_secondary());
        ui.painter()
            .rect_stroke(art_rect, 6.0, egui::Stroke::new(1.0_f32, border_bright()));
        let cover_rect = art_rect.shrink(1.0);
        let cover_response = if let Some(texture) = &current_cover {
            ui.put(
                cover_rect,
                egui::Image::from_texture(texture)
                    .fit_to_exact_size(cover_rect.size())
                    .maintain_aspect_ratio(true)
                    .rounding(5.0),
            )
        } else {
            ui.put(
                cover_rect,
                svg_image(
                    "defaultcover.svg",
                    include_bytes!("../assets/icons/defaultcover.svg"),
                    cover_rect.width(),
                    text_muted(),
                ),
            )
        };
        if let Some(error) = current_cover_error {
            cover_response.on_hover_text(format!("Pochette illisible : {error}"));
        }

        // Titre / artiste / album.
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(info_rect), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(style::bold(title, 17.0).color(accent())).truncate());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(current_artist)
                        .size(13.0)
                        .color(text_secondary()),
                )
                .truncate(),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(current_album)
                        .size(11.0)
                        .color(text_muted()),
                )
                .truncate(),
            );
        });

        // Visualiseur solaire.
        self.draw_visualizer(ui, visualizer_rect);

        // Volume.
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(volume_rect)
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                style::spaced_label(
                    ui,
                    "VOL",
                    egui::FontId::proportional(10.0),
                    text_muted(),
                    2.0,
                );
                let mut volume_setting = gain_to_python_volume(self.volume) as f32;
                if style::slider_v(ui, &mut volume_setting, 0.0..=125.0, 70.0, accent()).changed() {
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
                        .color(text_secondary()),
                );
            },
        );
    }

    /// Met à jour les niveaux de l'animation solaire : spectre réel du son joué
    /// (graves à gauche, aigus à droite, intensité en hauteur), puis lissage
    /// attaque 0,75 / chute 0,18 comme en Python.
    fn update_visual_levels(&mut self) {
        if self.visual_levels.len() != VISUAL_BANDS {
            self.visual_levels = vec![0.0; VISUAL_BANDS];
        }
        // Python tourne à ~30 images/s ; egui redessine à son rythme (souris,
        // etc.). On exprime donc le lissage en « pas de 33 ms » pour que la
        // vitesse de l'animation ne dépende pas de la cadence d'affichage.
        let now = Instant::now();
        let steps = self
            .visual_updated
            .map_or(1.0, |last| (now - last).as_secs_f32() / 0.033)
            .clamp(0.0, 4.0);
        self.visual_updated = Some(now);

        // Le karaoké suit le rythme même si l'animation solaire est désactivée.
        let playing = (self.session.visualizer_enabled || self.karaoke.open)
            && self.playback_state == PlaybackState::Playing;
        let target = if playing {
            match self.player.visual_tap().latest(&mut self.spectrum_samples) {
                Some(sample_rate) => {
                    self.spectrum
                        .analyze(&self.spectrum_samples, sample_rate, self.volume)
                }
                None => vec![0.0; VISUAL_BANDS],
            }
        } else {
            vec![0.0; VISUAL_BANDS]
        };
        for (level, target) in self.visual_levels.iter_mut().zip(target) {
            let rate: f32 = if target > *level { 0.75 } else { 0.18 };
            *level += (target - *level) * (1.0 - (1.0 - rate).powf(steps));
        }
        self.animation_phase = (self.animation_phase + 0.045 * steps) % std::f32::consts::TAU;
    }

    fn draw_visualizer(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        self.update_visual_levels();
        let enabled = self.session.visualizer_enabled;
        style::paint_visualizer(ui, rect, &self.visual_levels, self.animation_phase, enabled);
        let response = ui
            .interact(
                rect,
                egui::Id::new("solar-visualizer"),
                egui::Sense::click(),
            )
            .on_hover_text("Animation solaire — clic droit pour activer / désactiver");
        if response.secondary_clicked() {
            self.session.visualizer_enabled = !enabled;
            self.mark_session_dirty();
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if enabled {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
    }

    fn draw_progress(&mut self, ui: &mut egui::Ui) {
        let progress_style = self.session.progress_style.clone();
        let intensity = progress_style == "intensity" || progress_style == "intensity_centered";
        let centered = progress_style == "intensity_centered";
        let bar_height = if centered {
            42.0
        } else if intensity {
            30.0
        } else {
            22.0
        };
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), bar_height),
            egui::Sense::hover(),
        );
        let label_width = 45.0;
        let spacing = 8.0;
        let position_rect =
            egui::Rect::from_min_size(row.min, egui::vec2(label_width, row.height()));
        let duration_rect = egui::Rect::from_min_size(
            egui::pos2(row.right() - label_width, row.top()),
            egui::vec2(label_width, row.height()),
        );
        let bar_rect = egui::Rect::from_min_max(
            egui::pos2(position_rect.right() + spacing, row.top()),
            egui::pos2(duration_rect.left() - spacing, row.bottom()),
        );
        let mono = egui::FontId::monospace(11.0);
        ui.painter().text(
            position_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            format_clock(self.position),
            mono.clone(),
            text_secondary(),
        );
        ui.painter().text(
            duration_rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            self.duration
                .map(format_clock)
                .unwrap_or_else(|| "0:00".to_owned()),
            mono,
            text_secondary(),
        );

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
        let response = ui.interact(bar_rect, egui::Id::new("progress-bar"), sense);
        let mut progress = playback_progress(self.position, self.duration);
        let mut seek_target = None;
        if can_seek {
            if let Some(pointer) = response.interact_pointer_pos() {
                if response.dragged() || response.clicked() || response.drag_stopped() {
                    progress = ((pointer.x - bar_rect.left()) / bar_rect.width()).clamp(0.0, 1.0);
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
        if intensity {
            // Tant que l'analyse n'est pas finie, la barre affiche des points.
            style::paint_intensity_progress(
                ui,
                bar_rect,
                progress,
                &self.timeline_levels,
                centered,
            );
        } else {
            style::paint_classic_progress(ui, bar_rect, progress);
        }
        if let Some(position) = seek_target {
            self.seek_to(position);
        }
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
            self.restart_video_at(position);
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
        let next_metadata = next_track
            .and_then(|path| self.track_metadata.get(path))
            .and_then(|metadata| metadata.as_ref().ok());
        let next_cover = next_metadata.and_then(|metadata| metadata.cover.clone());
        let next_cover_error = next_metadata.and_then(|metadata| metadata.cover_error.clone());
        let next_details = next_metadata
            .map(|metadata| {
                if metadata.display.artist.is_empty() {
                    "Artiste inconnu".to_owned()
                } else {
                    metadata.display.artist.clone()
                }
            })
            .unwrap_or_else(|| {
                if next_track.is_some() {
                    "Artiste inconnu".to_owned()
                } else {
                    "—".to_owned()
                }
            });
        let can_previous = self.previous_index().is_some();
        let can_next = self.next_index().is_some();
        let can_play = !self.playlist.is_empty() && self.playback_state != PlaybackState::Loading;
        let can_stop = !matches!(
            self.playback_state,
            PlaybackState::Stopped | PlaybackState::Finished
        );

        let (row, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 62.0), egui::Sense::hover());
        // 3 boutons de mode (32) + 24 + prev/stop (66) + play (78) + next (66) + 3×8.
        let group_width = 32.0 * 3.0 + 4.0 * 2.0 + 24.0 + 66.0 * 3.0 + 78.0 + 8.0 * 3.0;
        let group_rect = egui::Rect::from_center_size(row.center(), egui::vec2(group_width, 62.0));
        ui.allocate_new_ui(
            egui::UiBuilder::new()
                .max_rect(group_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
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
                if mode_button(
                    ui,
                    svg_image(loop_icon, loop_bytes, 18.0, accent()),
                    true,
                    loop_tooltip,
                )
                .clicked()
                {
                    self.toggle_loop_mode();
                }
                ui.add_space(4.0);
                let (order_icon, order_bytes, order_tooltip) = match self.playback_order {
                    PlaybackOrder::Sequential => (
                        "sequential.svg",
                        include_bytes!("../assets/icons/sequential.svg").as_slice(),
                        "Lecture séquentielle",
                    ),
                    PlaybackOrder::Random => (
                        "aleatoire.svg",
                        include_bytes!("../assets/icons/aleatoire.svg").as_slice(),
                        "Lecture aléatoire",
                    ),
                };
                if mode_button(
                    ui,
                    svg_image(order_icon, order_bytes, 18.0, accent()),
                    true,
                    order_tooltip,
                )
                .clicked()
                {
                    self.toggle_playback_order();
                }
                ui.add_space(4.0);
                let favorite_label = if current_is_favorite {
                    "Retirer des coups de coeur"
                } else {
                    "Ajouter aux coups de coeur"
                };
                if mode_button(
                    ui,
                    heart_image(
                        current_is_favorite,
                        24.0,
                        if has_current_track {
                            accent()
                        } else {
                            border_bright()
                        },
                    ),
                    has_current_track,
                    favorite_label,
                )
                .clicked()
                {
                    self.toggle_current_track_favorite();
                }
                ui.add_space(24.0);

                let transport_size = egui::vec2(66.0, 50.0);
                let (response, rect, _) = style::round_button(
                    ui,
                    transport_size,
                    18.0,
                    bg_secondary(),
                    bg_secondary(),
                    border(),
                    accent(),
                    can_previous,
                );
                paint_icon_in(
                    ui,
                    rect,
                    svg_image(
                        "preview.svg",
                        include_bytes!("../assets/icons/preview.svg"),
                        24.0,
                        if can_previous {
                            accent()
                        } else {
                            border_bright()
                        },
                    ),
                );
                if response.on_hover_text("Morceau précédent").clicked() {
                    self.previous_track();
                }
                ui.add_space(8.0);

                let (response, rect, _) = style::round_button(
                    ui,
                    transport_size,
                    18.0,
                    bg_secondary(),
                    bg_secondary(),
                    border(),
                    accent(),
                    can_stop,
                );
                paint_icon_in(
                    ui,
                    rect,
                    svg_image(
                        "stop.svg",
                        include_bytes!("../assets/icons/stop.svg"),
                        24.0,
                        if can_stop { accent() } else { border_bright() },
                    ),
                );
                if response.on_hover_text("Stop").clicked() {
                    self.stop_playback();
                }
                ui.add_space(8.0);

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
                let (response, rect, _) = style::round_button(
                    ui,
                    egui::vec2(78.0, 62.0),
                    24.0,
                    accent(),
                    accent_hover(),
                    accent(),
                    accent_hover(),
                    can_play,
                );
                paint_icon_in(
                    ui,
                    rect,
                    svg_image(play_filename, play_bytes, 24.0, play_icon_color()),
                );
                if response.on_hover_text("Lecture / Pause").clicked() {
                    self.toggle_playback();
                }
                ui.add_space(8.0);

                let (response, rect, _) = style::round_button(
                    ui,
                    transport_size,
                    18.0,
                    bg_secondary(),
                    bg_secondary(),
                    border(),
                    accent(),
                    can_next,
                );
                paint_icon_in(
                    ui,
                    rect,
                    svg_image(
                        "next.svg",
                        include_bytes!("../assets/icons/next.svg"),
                        24.0,
                        if can_next { accent() } else { border_bright() },
                    ),
                );
                if response.on_hover_text("Morceau suivant").clicked() {
                    self.next_track();
                }
            },
        );

        // Carte « Prochain ».
        let card_width = row.width().min(290.0);
        let preview_rect = egui::Rect::from_min_size(
            egui::pos2(row.right() - card_width, row.top()),
            egui::vec2(card_width, 62.0),
        );
        ui.painter().rect_filled(preview_rect, 6.0, bg_list());
        ui.painter().rect_stroke(
            preview_rect,
            6.0,
            egui::Stroke::new(1.0_f32, border_bright()),
        );
        let cover_rect = egui::Rect::from_min_size(
            preview_rect.min + egui::vec2(8.0, 8.0),
            egui::vec2(46.0, 46.0),
        );
        ui.painter().rect_filled(cover_rect, 0.0, bg_secondary());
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
                    text_muted(),
                ),
            )
        };
        if let Some(error) = &next_cover_error {
            cover_response.on_hover_text(format!("Pochette illisible : {error}"));
        }
        let text_rect = egui::Rect::from_min_max(
            egui::pos2(preview_rect.left() + 62.0, preview_rect.top() + 2.0),
            egui::pos2(preview_rect.right() - 8.0, preview_rect.bottom() - 2.0),
        );
        let clipped = ui.painter().with_clip_rect(text_rect);
        clipped.text(
            egui::pos2(text_rect.left(), preview_rect.top() + 12.0),
            egui::Align2::LEFT_CENTER,
            "Prochain :",
            egui::FontId::proportional(10.0),
            accent(),
        );
        clipped.text(
            egui::pos2(text_rect.left(), preview_rect.top() + 29.0),
            egui::Align2::LEFT_CENTER,
            &next_title,
            style::bold_font(12.0),
            text_primary(),
        );
        clipped.text(
            egui::pos2(text_rect.left(), preview_rect.top() + 47.0),
            egui::Align2::LEFT_CENTER,
            &next_details,
            egui::FontId::proportional(10.0),
            text_secondary(),
        );
        ui.interact(
            preview_rect,
            egui::Id::new("next-track-card"),
            egui::Sense::hover(),
        )
        .on_hover_text(next_title);
    }

    fn draw_tabs(&mut self, ui: &mut egui::Ui, hovering_files: bool) {
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut selected_rect = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (index, (label, icon_name, icon_bytes)) in TABS.iter().enumerate() {
                let selected = self.selected_tab == index;
                let response = style::paint_tab(
                    ui,
                    label,
                    Some(white_image(icon_name, icon_bytes)),
                    selected,
                );
                if selected {
                    selected_rect = Some(response.rect);
                }
                if response.clicked() {
                    self.selected_tab = index;
                    self.mark_session_dirty();
                }
            }
        });
        let rounding = egui::Rounding {
            nw: 0.0,
            ne: 8.0,
            sw: 8.0,
            se: 8.0,
        };
        egui::Frame::none()
            .fill(bg())
            .stroke(egui::Stroke::new(1.0_f32, border()))
            .rounding(rounding)
            .inner_margin(egui::Margin::same(1.0))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 6.0);
                self.draw_active_tab(ui, hovering_files);
            });
        if let Some(tab) = selected_rect {
            // L'onglet actif se fond dans le cadre (pas de bordure basse).
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(tab.left() + 1.0, tab.bottom() - 1.0),
                    egui::pos2(tab.right() - 1.0, tab.bottom() + 1.0),
                ),
                0.0,
                bg(),
            );
        }
    }

    fn draw_status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(playback_state_label(self.playback_state))
                    .size(11.0)
                    .color(text_muted()),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(scan) = &self.library_scan {
                    ui.label(
                        egui::RichText::new(format!(
                            "Indexation de la bibliothèque — {}",
                            scan.progress
                        ))
                        .size(11.0)
                        .color(egui::Color32::from_rgb(138, 122, 88)),
                    );
                    ui.spinner();
                }
                if let Some(warning) = &self.persistence_warning {
                    ui.label(
                        egui::RichText::new(warning)
                            .size(11.0)
                            .color(egui::Color32::from_rgb(255, 190, 90)),
                    );
                }
            });
        });
    }

    fn draw_playlist_tab(&mut self, ui: &mut egui::Ui, hovering_files: bool) {
        let favorites_available = favorites_playlist_index(&self.custom_playlists)
            .is_some_and(|index| !self.custom_playlists.playlists[index].tracks.is_empty());
        let mut selected_mood = None;
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_text_button(
                ui,
                "ajout.svg",
                include_bytes!("../assets/icons/ajout.svg"),
                "Ajouter",
                18.0,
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
                18.0,
                self.folder_scan.is_none(),
            )
            .clicked()
            {
                self.open_folder_dialog();
            }
            if icon_text_button(
                ui,
                "vinyle.svg",
                include_bytes!("../assets/icons/vinyle.svg"),
                "CD audio",
                18.0,
                true,
            )
            .on_hover_text("Ajouter les pistes du CD audio inséré")
            .clicked()
            {
                self.open_cd_dialog();
            }
            if icon_text_button(
                ui,
                "retirer.svg",
                include_bytes!("../assets/icons/retirer.svg"),
                "Retirer",
                18.0,
                self.selected_index.is_some(),
            )
            .clicked()
            {
                if let Some(index) = self.selected_index {
                    self.remove_track(index);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(2.0);
                if icon_text_button(
                    ui,
                    "corbeille.svg",
                    include_bytes!("../assets/icons/corbeille.svg"),
                    "Vider",
                    18.0,
                    !self.playlist.is_empty(),
                )
                .clicked()
                {
                    self.clear_playlist();
                }
            });
        });
        let known_total: Duration = self
            .playlist
            .iter()
            .filter_map(|path| self.track_metadata.get(path))
            .filter_map(|metadata| metadata.as_ref().ok())
            .filter_map(|metadata| metadata.display.duration)
            .sum();
        let count_text = match (self.playlist.len(), known_total.is_zero()) {
            (0, _) => "0 morceau".to_owned(),
            (1, true) => "1 morceau".to_owned(),
            (count, true) => format!("{count} morceaux"),
            (count, false) => format!(
                "{count} morceau{} · {}",
                if count > 1 { "x" } else { "" },
                format_clock(known_total)
            ),
        };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(count_text)
                        .size(11.0)
                        .color(text_muted()),
                );
            });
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
            ui.label(egui::RichText::new(feedback).color(text_secondary()));
        }
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            ui.spacing_mut().item_spacing.x = 4.0;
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
                if icon_text_button(ui, icon_name, icon_bytes, mood, 20.0, true).clicked() {
                    selected_mood = Some(mood.to_owned());
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(2.0);
                if icon_text_button(
                    ui,
                    "heart.svg",
                    include_bytes!("../assets/icons/heart.svg"),
                    "Coups de coeur",
                    20.0,
                    favorites_available,
                )
                .clicked()
                {
                    self.play_favorites();
                }
                if icon_text_button(
                    ui,
                    "mesplaylists.svg",
                    include_bytes!("../assets/icons/mesplaylists.svg"),
                    "Mes Playlists",
                    20.0,
                    true,
                )
                .clicked()
                {
                    self.selected_tab = 2;
                    self.mark_session_dirty();
                }
            });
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

        const ROW_HEIGHT: f32 = 36.0;
        let list_frame = egui::Frame::none()
            .fill(bg_list())
            .stroke(egui::Stroke::new(1.0_f32, border()))
            .rounding(8.0)
            .inner_margin(egui::Margin::same(1.0));
        let mut play_request = None;
        let mut remove_request = None;
        let mut reorder_request = None;
        let mut favorite_request: Option<PathBuf> = None;
        let mut reveal_request: Option<PathBuf> = None;
        list_frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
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
                        .color(text_primary()),
                    );
                    ui.label(
                        egui::RichText::new("Ajoutez des fichiers audio ou déposez-les ici.")
                            .color(text_secondary()),
                    );
                });
                return;
            }
            let query = self.queue_filter_text.to_lowercase();
            let visible: Vec<usize> = (0..self.playlist.len())
                .filter(|&index| {
                    query.is_empty()
                        || path_display_name(&self.playlist[index])
                            .to_lowercase()
                            .contains(&query)
                })
                .collect();
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, ROW_HEIGHT, visible.len(), |ui, range| {
                    for &index in &visible[range] {
                        let path = self.playlist[index].clone();
                        let is_video = classify_media_file(&path) == MediaKind::Video;
                        let filename = path_display_name(&path);
                        let metadata = self.track_metadata.get(&path);
                        let artist = metadata
                            .and_then(|result| result.as_ref().ok())
                            .map(|metadata| metadata.display.artist.clone())
                            .filter(|artist| !artist.is_empty());
                        let label = if is_video {
                            format!("[Vidéo] {filename}")
                        } else {
                            match &artist {
                                Some(artist) => {
                                    format!("{} — {artist}", self.display_track_title(&path))
                                }
                                None => self.display_track_title(&path),
                            }
                        };
                        let tooltip = match metadata {
                            Some(Ok(metadata)) => {
                                let mut parts = vec![label.clone()];
                                if !metadata.display.album.is_empty() {
                                    parts.push(metadata.display.album.clone());
                                }
                                if let Some(duration) = metadata.display.duration {
                                    parts.push(format_duration(duration));
                                }
                                parts.join(" · ")
                            }
                            Some(Err(error)) => format!("Métadonnées indisponibles : {error}"),
                            None if self.pending_track_metadata.contains(&path) => {
                                "Chargement des métadonnées…".to_owned()
                            }
                            None => label.clone(),
                        };
                        let active = self.current_index == Some(index)
                            && matches!(
                                self.playback_state,
                                PlaybackState::Playing | PlaybackState::Paused
                            );
                        let selected = self.selected_index == Some(index);
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), ROW_HEIGHT),
                            egui::Sense::click_and_drag(),
                        );
                        let is_favorite = path
                            .to_str()
                            .map(|text| {
                                is_favorite_path(&self.custom_playlists, text).unwrap_or(false)
                            })
                            .unwrap_or(false);
                        let heart_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.right() - 22.0, rect.center().y),
                            egui::vec2(32.0, 32.0),
                        );
                        let over_heart = ui.rect_contains_pointer(heart_rect);
                        let hovered = response.hovered() || over_heart;
                        {
                            let painter = ui.painter();
                            if selected {
                                painter.rect_filled(rect, 0.0, highlight_bg());
                                painter.rect_filled(
                                    egui::Rect::from_min_size(
                                        rect.min,
                                        egui::vec2(3.0, rect.height()),
                                    ),
                                    0.0,
                                    accent(),
                                );
                            } else if hovered {
                                painter.rect_filled(rect, 0.0, bg_secondary());
                            }
                            painter.hline(
                                rect.x_range(),
                                rect.bottom() - 0.5,
                                egui::Stroke::new(1.0_f32, bg_secondary()),
                            );
                            let color = if selected || active {
                                accent()
                            } else {
                                text_primary()
                            };
                            let font = if active {
                                style::bold_font(13.0)
                            } else {
                                egui::FontId::proportional(13.0)
                            };
                            let text = if active {
                                format!("▶ {label}")
                            } else {
                                label.clone()
                            };
                            let text_rect = egui::Rect::from_min_max(
                                egui::pos2(rect.left() + 10.0, rect.top()),
                                egui::pos2(rect.right() - 44.0, rect.bottom()),
                            );
                            painter.with_clip_rect(text_rect).text(
                                egui::pos2(text_rect.left(), rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                text,
                                font,
                                color,
                            );
                        }
                        if response.dnd_hover_payload::<usize>().is_some() {
                            ui.painter().hline(
                                rect.x_range(),
                                rect.top() + 1.0,
                                egui::Stroke::new(2.0_f32, accent()),
                            );
                        }
                        if is_favorite || hovered {
                            let heart = ui.interact(
                                heart_rect,
                                egui::Id::new(("queue-heart", index)),
                                egui::Sense::click(),
                            );
                            heart_image(is_favorite, 24.0, accent()).paint_at(
                                ui,
                                egui::Rect::from_center_size(
                                    heart_rect.center(),
                                    egui::vec2(24.0, 24.0),
                                ),
                            );
                            if heart.clicked() {
                                favorite_request = Some(path.clone());
                            }
                            heart.on_hover_text(if is_favorite {
                                "Retirer des coups de coeur"
                            } else {
                                "Ajouter aux coups de coeur"
                            });
                        }
                        response.dnd_set_drag_payload(index);
                        if let Some(from) = response.dnd_release_payload::<usize>() {
                            reorder_request = Some((*from, index));
                        }
                        if response.clicked() && !over_heart {
                            if self.current_index.is_none() && self.selected_index != Some(index) {
                                self.reset_persisted_position();
                            }
                            self.selected_index = Some(index);
                            if self.current_index.is_none() {
                                self.set_shuffle_position(index);
                            }
                            self.mark_session_dirty();
                        }
                        if response.double_clicked() && !over_heart {
                            play_request = Some(index);
                        }
                        response.on_hover_text(tooltip).context_menu(|ui| {
                            if ui.button("▶  Lire ce morceau").clicked() {
                                play_request = Some(index);
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("✕  Retirer de la liste").clicked() {
                                remove_request = Some(index);
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("📁  Ouvrir dans l’explorateur").clicked() {
                                reveal_request = Some(path.clone());
                                ui.close_menu();
                            }
                        });
                    }
                });
        });
        if let Some(path) = favorite_request {
            self.toggle_favorite_path(path);
        }
        if let Some(path) = reveal_request {
            reveal_in_file_manager(&path);
        }
        if let Some(index) = remove_request {
            self.remove_track(index);
        } else if let Some(index) = play_request {
            self.play_index(index);
        } else if let Some((from, to)) = reorder_request {
            self.move_queue_track(from, to);
        }
    }

    fn draw_active_tab(&mut self, ui: &mut egui::Ui, hovering_files: bool) {
        match self.selected_tab {
            0 => self.draw_playlist_tab(ui, hovering_files),
            1 => self.draw_video_tab(ui),
            2 => self.draw_playlists_tab(ui),
            // Gère son propre défilement, donc hors de la ScrollArea commune.
            8 => self.draw_lyrics_tab(ui),
            tab => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match tab {
                        3 => self.draw_spatial_tab(ui),
                        4 => self.draw_equalizer_tab(ui),
                        5 => self.draw_rotation_tab(ui),
                        6 => self.draw_vinyl_tab(ui),
                        _ => self.draw_settings_tab(ui),
                    });
            }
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
            action: SearchAction::PlayPlaylist(playlist.id.clone()),
        });
    }
    results
}

/// Icônes qui gardent leurs propres couleurs (pas de teinte du thème).
const MULTICOLOR_ICONS: [&str; 1] = ["defaultcover.svg"];

/// Les SVG sont dessinés avec la couleur d'accent par défaut (`#f5a623`, et
/// `#1e1a12` pour lecture/pause). Le `tint` d'egui MULTIPLIE les couleurs : une
/// icône ambre teintée avec un autre accent deviendrait terne ou noire. On
/// passe donc les icônes en blanc une fois pour toutes ; le `tint` donne alors
/// exactement la couleur du thème (équivalent du `SourceIn` de Qt côté Python).
fn white_svg(filename: &'static str, bytes: &'static [u8]) -> Arc<[u8]> {
    type WhiteIcons = std::sync::Mutex<HashMap<&'static str, Arc<[u8]>>>;
    static CACHE: OnceLock<WhiteIcons> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Arc::clone(cache.entry(filename).or_insert_with(|| {
        let text = String::from_utf8_lossy(bytes)
            .replace("#f5a623", "#ffffff")
            .replace("#1e1a12", "#ffffff");
        Arc::from(text.into_bytes())
    }))
}

/// Icône SVG teintée avec une couleur du thème (voir `white_svg`).
fn svg_image(
    filename: &'static str,
    bytes: &'static [u8],
    size: f32,
    tint: egui::Color32,
) -> egui::Image<'static> {
    if MULTICOLOR_ICONS.contains(&filename) {
        return egui::Image::from_bytes(format!("bytes://{filename}"), bytes)
            .fit_to_exact_size(egui::vec2(size, size))
            .tint(tint);
    }
    egui::Image::from_bytes(
        // La taille fait partie de l'adresse : egui 0.29 met la texture en cache
        // par adresse seule, et agrandirait sinon une version plus petite (flou).
        format!("bytes://white-{size}-{filename}"),
        egui::load::Bytes::Shared(white_svg(filename, bytes)),
    )
    .fit_to_exact_size(egui::vec2(size, size))
    .tint(tint)
}

/// Icône blanche à la taille native, pour les onglets (la teinte est donnée au
/// dessin, voir `style::paint_tab`).
fn white_image(filename: &'static str, bytes: &'static [u8]) -> egui::Image<'static> {
    egui::Image::from_bytes(
        format!("bytes://white-{filename}"),
        egui::load::Bytes::Shared(white_svg(filename, bytes)),
    )
}

/// Luminance relative (WCAG) d'une couleur.
fn relative_luminance(color: egui::Color32) -> f32 {
    let linear = |channel: u8| {
        let value = f32::from(channel) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

fn contrast_ratio(a: egui::Color32, b: egui::Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Couleur de l'icône lecture/pause, posée sur le bouton d'**accent** (elle ne
/// peut donc pas avoir la couleur d'accent comme les autres icônes). Règle de
/// la version Python : la couleur de fond des boutons, ou blanc si ce fond est
/// clair. Garde-fou en plus : si le résultat se confond avec l'accent, on prend
/// noir ou blanc selon la clarté de l'accent.
fn play_icon_color_for(button_background: egui::Color32, accent: egui::Color32) -> egui::Color32 {
    let lightness = (u16::from(
        button_background
            .r()
            .max(button_background.g())
            .max(button_background.b()),
    ) + u16::from(
        button_background
            .r()
            .min(button_background.g())
            .min(button_background.b()),
    )) / 2;
    let preferred = if lightness > 150 {
        egui::Color32::WHITE
    } else {
        button_background
    };
    if contrast_ratio(preferred, accent) >= 2.5 {
        return preferred;
    }
    if relative_luminance(accent) > 0.4 {
        egui::Color32::from_rgb(20, 20, 20)
    } else {
        egui::Color32::WHITE
    }
}

fn play_icon_color() -> egui::Color32 {
    play_icon_color_for(btn_bg(), accent())
}

fn icon_text_button(
    ui: &mut egui::Ui,
    filename: &'static str,
    bytes: &'static [u8],
    label: &str,
    icon_size: f32,
    enabled: bool,
) -> egui::Response {
    let tint = if enabled { accent() } else { border_bright() };
    ui.add_enabled(
        enabled,
        egui::Button::image_and_text(svg_image(filename, bytes, icon_size, tint), label),
    )
}

/// Bouton carré 32×32 des modes de lecture (boucle, ordre, favori).
fn mode_button(
    ui: &mut egui::Ui,
    icon: egui::Image<'static>,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let (response, rect, _) = style::round_button(
        ui,
        egui::vec2(32.0, 32.0),
        6.0,
        bg_secondary(),
        bg_secondary(),
        border_bright(),
        accent(),
        enabled,
    );
    icon.paint_at(
        ui,
        egui::Rect::from_center_size(rect.center(), icon_size_of(&icon)),
    );
    response.on_hover_text(tooltip)
}

fn icon_size_of(icon: &egui::Image<'_>) -> egui::Vec2 {
    icon.size().unwrap_or(egui::vec2(18.0, 18.0))
}

fn paint_icon_in(ui: &egui::Ui, rect: egui::Rect, icon: egui::Image<'static>) {
    icon.paint_at(
        ui,
        egui::Rect::from_center_size(rect.center(), icon_size_of(&icon)),
    );
}

/// Cœur des favoris : plein s'il est actif, contour sinon (comme Python).
fn heart_image(favorite: bool, size: f32, tint: egui::Color32) -> egui::Image<'static> {
    static OUTLINE: OnceLock<Arc<[u8]>> = OnceLock::new();
    // Le contour est en blanc dès la source : la teinte donne la couleur du thème.
    if favorite {
        return svg_image(
            "heart.svg",
            include_bytes!("../assets/icons/heart.svg"),
            size,
            tint,
        );
    }
    let bytes = OUTLINE.get_or_init(|| {
        let text = String::from_utf8_lossy(include_bytes!("../assets/icons/heart.svg")).replace(
            "fill:#f5a623;fill-opacity:1;stroke-width:1.50733",
            "fill:none;stroke:#ffffff;stroke-width:4;stroke-linejoin:round;stroke-linecap:round",
        );
        Arc::from(text.into_bytes().into_boxed_slice())
    });
    egui::Image::from_bytes(
        format!("bytes://heart-outline-{size}.svg"),
        egui::load::Bytes::Shared(Arc::clone(bytes)),
    )
    .fit_to_exact_size(egui::vec2(size, size))
    .tint(tint)
}

impl eframe::App for SolarSoundApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_folder_scan();
        self.poll_library_index_scan();
        self.poll_track_metadata(context);
        self.sync_theme(context);
        self.sync_spatial_config();
        self.poll_timeline_analysis(context);
        self.poll_cd_metadata(context);
        self.receive_player_events();
        self.update_video_frame(context);
        self.draw_cd_picker(context);
        self.poll_playlist_job(context);
        let dropped_files = context.input(|input| input.raw.dropped_files.clone());
        // Sur « Mes Playlists », un dossier déposé devient une playlist.
        let on_playlists_tab = self.selected_tab == 2;
        let (folders, dropped_files): (Vec<_>, Vec<_>) =
            dropped_files.into_iter().partition(|file| {
                on_playlists_tab && file.path.as_ref().is_some_and(|path| path.is_dir())
            });
        if !folders.is_empty() {
            self.drop_folders_on_playlists(folders.into_iter().filter_map(|f| f.path).collect());
        }
        for file in dropped_files {
            if let Some(path) = file.path {
                match classify_media_file(&path) {
                    MediaKind::Audio | MediaKind::Video => self.add_files([path]),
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

        // En plein écran, Échap, Espace, flèches… sont gérés par l'écran vidéo.
        self.handle_karaoke_escape(context);
        if !self.video_fullscreen {
            self.handle_shortcuts(context);
        }
        if self.video_fullscreen {
            self.draw_video_fullscreen(context);
        } else if self.karaoke.open {
            self.draw_karaoke(context);
        } else {
            egui::TopBottomPanel::top("menu-bar")
                .frame(
                    egui::Frame::none()
                        .fill(bg_list())
                        .inner_margin(egui::Margin::symmetric(4.0, 4.0)),
                )
                .show_separator_line(false)
                .show(context, |ui| {
                    self.draw_menu_bar(ui);
                });
            egui::TopBottomPanel::bottom("status-bar")
                .frame(
                    egui::Frame::none()
                        .fill(bg_list())
                        .inner_margin(egui::Margin::symmetric(10.0, 3.0)),
                )
                .show_separator_line(false)
                .show(context, |ui| {
                    let top = ui.max_rect().top() - 3.0;
                    let range = context.screen_rect().x_range();
                    ui.painter()
                        .hline(range, top, egui::Stroke::new(1.0_f32, border()));
                    self.draw_status_bar(ui);
                });
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::none()
                        .fill(bg())
                        .inner_margin(egui::Margin::symmetric(12.0, 8.0)),
                )
                .show(context, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    self.draw_header(ui);
                    let (line, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 1.0),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(line, 0.0, border());
                    self.draw_track_area(ui);
                    self.draw_progress(ui);
                    self.draw_transport(ui);
                    self.draw_tabs(ui, hovering_files);
                });
        }
        self.draw_playlist_dialogs(context);
        let title = match self
            .current_index
            .and_then(|index| self.playlist.get(index))
        {
            Some(path) if self.playback_state != PlaybackState::Stopped => {
                format!("{} — SolarSound", self.display_track_title(path))
            }
            _ => "SolarSound".to_owned(),
        };
        if title != self.window_title {
            context.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
        self.update_preview(context);
        if !self.video_fullscreen && !self.karaoke.open {
            self.capture_window_state(context);
        }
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

/// Audio ou vidéo : tout ce que le lecteur sait jouer.
fn is_playable_media(path: &Path) -> bool {
    classify_media_file(path) != MediaKind::Unsupported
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
            } else if (file_type.is_file() || file_type.is_symlink()) && is_playable_media(&path) {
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

fn reveal_in_file_manager(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

fn format_clock(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds >= 3_600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3_600,
            (seconds / 60) % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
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
    use super::tracks::TrackMetadataLoader;
    use super::{
        add_paths_to_custom_playlist, append_paths_to_queue, available_playlist_paths,
        build_search_results, classify_media_file, collect_audio_files, create_custom_playlist,
        create_playlist_folder, delete_custom_playlist, delete_playlist_folder,
        favorites_playlist_index, format_duration, gain_to_python_volume, generate_mood_mix,
        is_favorite_path, loop_mode_value, move_item, move_playlist_folder_step,
        move_playlist_step, move_playlist_to_folder, moved_index, next_loop_mode,
        next_playback_index, next_playlist_index, path_display_name, play_mode_value,
        playback_modes, playback_progress, previous_playback_index, previous_playlist_index,
        python_volume_to_gain, remove_custom_playlist_track, rename_custom_playlist,
        rename_playlist_folder, scan_library_index, set_custom_playlist_moods,
        set_playlist_folder_expanded, shuffled_indices, spawn_folder_scan, startup_resume_position,
        toggle_favorite, FolderScanEvent, FolderScanResult, LibraryIndexOutcome, LoopMode,
        MediaKind, PlaybackOrder, SearchAction,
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
                && result.action == SearchAction::PlayPlaylist("blue-mix".to_owned())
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
    fn play_icon_contrasts_with_the_accent_button() {
        let amber = super::egui::Color32::from_rgb(245, 166, 35);
        let dark = super::egui::Color32::from_rgb(30, 26, 18);
        // Thème par défaut : l'icône garde la couleur de fond des boutons.
        assert_eq!(super::play_icon_color_for(dark, amber), dark);
        // Fond de bouton clair : blanc, sauf si l'accent est lui-même clair.
        let light = super::egui::Color32::from_rgb(235, 235, 235);
        let blue = super::egui::Color32::from_rgb(20, 60, 160);
        assert_eq!(
            super::play_icon_color_for(light, blue),
            super::egui::Color32::WHITE
        );
        assert_ne!(
            super::play_icon_color_for(light, amber),
            super::egui::Color32::WHITE
        );
        // Fond de bouton sombre sur accent sombre : jamais invisible.
        let navy = super::egui::Color32::from_rgb(10, 20, 60);
        assert_eq!(
            super::play_icon_color_for(navy, blue),
            super::egui::Color32::WHITE
        );
    }

    #[test]
    fn icons_are_whitened_so_the_theme_tint_is_exact() {
        let play = String::from_utf8(
            super::white_svg("play.svg", include_bytes!("../assets/icons/play.svg")).to_vec(),
        )
        .unwrap();
        assert!(!play.contains("#1e1a12") && play.contains("fill:#ffffff"));
        let next = String::from_utf8(
            super::white_svg("next.svg", include_bytes!("../assets/icons/next.svg")).to_vec(),
        )
        .unwrap();
        assert!(!next.contains("#f5a623"));
    }

    #[test]
    fn surround_panels_start_from_the_engine_defaults() {
        // Les curseurs affichés au premier lancement = réglages réels du moteur.
        let panels = super::panels::PanelState::default();
        assert_eq!(panels.spatial_config(), super::SpatialConfig::default());
    }

    #[test]
    fn surround_panels_round_trip_the_engine_configuration() {
        let config = super::SpatialConfig {
            gain_fl: 0.4,
            gain_c: 1.2,
            gain_fr: 0.9,
            gain_sl: 0.3,
            gain_sr: 1.7,
            gain_lfe: 0.5,
            double_front_to_surround: false,
            surround_blend: 0.25,
            phase_to_surround: true,
            phase_rear_blend: 0.35,
            mix_to_lfe: false,
            lfe_low_pass_hz: 150.0,
            lfe_gain: 1.6,
            master_volume: 1.0,
            stereo_separation: 0.5,
            mix_mono: false,
            invert_stereo: true,
            rotation_enabled: true,
            rotation_speed: 0.6,
            rotation_spread: 0.9,
        };
        let panels = super::panels::PanelState::with_spatial(&config);
        assert_eq!(panels.spatial_config(), config);
    }

    #[test]
    fn cd_tracks_are_audio_and_get_a_readable_name() {
        let cd_track = PathBuf::from("cdda:///D:/track/7");
        assert_eq!(classify_media_file(&cd_track), MediaKind::Audio);
        assert_eq!(path_display_name(&cd_track), "Piste 07 (D:)");
        assert_eq!(path_display_name(&PathBuf::from("musique/a.mp3")), "a.mp3");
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
        let loader = TrackMetadataLoader::new(None).unwrap();

        loader.request(path.clone()).unwrap();
        // Les textes arrivent d'abord, la pochette ensuite.
        let first = loader.events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(first.result.unwrap().cover_pending);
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
    fn playlist_loading_keeps_videos_and_skips_missing_and_unsupported_media() {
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
        assert_eq!(availability.paths, vec![available, video]);
        assert_eq!(availability.missing, 1);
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

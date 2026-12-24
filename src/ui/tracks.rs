//! Chargement des métadonnées et pochettes en arrière-plan : plusieurs fils en
//! parallèle, une seule réduction par pochette, et un cache sur disque pour que
//! le lancement suivant soit immédiat.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use solarsound::metadata::{decode_cover_art_thumbnail, read_audio_metadata, CoverArtThumbnail};

use super::TrackDisplayMetadata;

pub(super) struct TrackMetadataEvent {
    pub(super) path: PathBuf,
    pub(super) result: Result<LoadedTrackMetadata, String>,
}

pub(super) struct LoadedTrackMetadata {
    pub(super) display: TrackDisplayMetadata,
    pub(super) cover_thumbnail: Option<Arc<CoverArtThumbnail>>,
    /// Identifie la pochette : les pistes d'un album partagent la même image.
    pub(super) cover_key: Option<u64>,
    pub(super) cover_error: Option<String>,
    /// Les textes sont prêts, la pochette suivra dans un second message.
    pub(super) cover_pending: bool,
}

/// Dates et taille : si l'une change, le fichier est relu. La date du dossier
/// couvre l'ajout d'une image « folder.jpg ».
type Stamp = (u64, u64, u64);

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    stamp: Stamp,
    title: String,
    artist: String,
    album: String,
    duration: Option<f64>,
    cover: Option<u64>,
    cover_error: Option<String>,
}

type Thumbnail = Result<Arc<CoverArtThumbnail>, String>;

#[derive(Default)]
struct Shared {
    directory: Option<PathBuf>,
    index: Mutex<HashMap<String, Entry>>,
    changed: AtomicBool,
    /// Demandes pas encore traitées.
    pending: AtomicUsize,
    thumbnails: Mutex<HashMap<u64, Arc<OnceLock<Thumbnail>>>>,
}

pub(super) struct TrackMetadataLoader {
    shared: Arc<Shared>,
    requests: Option<mpsc::Sender<PathBuf>>,
    pub(super) events: Receiver<TrackMetadataEvent>,
    cancel: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

impl TrackMetadataLoader {
    /// `directory` : où conserver le cache (aucun si `None`).
    pub(super) fn new(directory: Option<PathBuf>) -> io::Result<Self> {
        let index = directory
            .as_ref()
            .and_then(|dir| fs::read(dir.join("index.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let shared = Arc::new(Shared {
            directory,
            index: Mutex::new(index),
            ..Shared::default()
        });
        let (requests, receiver) = mpsc::channel::<PathBuf>();
        let receiver = Arc::new(Mutex::new(receiver));
        let (event_sender, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let count = thread::available_parallelism()
            .map_or(2, |cores| cores.get())
            .clamp(2, 8);
        let mut workers = Vec::new();
        for _ in 0..count {
            let (shared, receiver) = (Arc::clone(&shared), Arc::clone(&receiver));
            let (sender, cancel) = (event_sender.clone(), Arc::clone(&cancel));
            let worker = thread::Builder::new()
                .name("solarsound-track-metadata".to_owned())
                .spawn(move || loop {
                    // Le verrou est rendu dès qu'un chemin est reçu.
                    let next = receiver
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recv();
                    let Ok(path) = next else { break };
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    shared.load(path, &sender);
                    if shared.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
                        shared.save();
                    }
                })?;
            workers.push(worker);
        }
        Ok(Self {
            shared,
            requests: Some(requests),
            events,
            cancel,
            workers,
        })
    }

    pub(super) fn request(&self, path: PathBuf) -> io::Result<()> {
        let stopped = || io::Error::other("le chargement des métadonnées est arrêté");
        let requests = self.requests.as_ref().ok_or_else(stopped)?;
        // Compté avant l'envoi, pour qu'un fil ne puisse pas terminer d'abord.
        self.shared.pending.fetch_add(1, Ordering::AcqRel);
        requests.send(path).map_err(|_| stopped())
    }
}

impl Drop for TrackMetadataLoader {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        // Fermer le canal réveille les fils en attente.
        self.requests = None;
        for worker in self.workers.drain(..) {
            if worker.join().is_err() {
                eprintln!("le thread de métadonnées SolarSound s’est terminé anormalement");
            }
        }
        // Fermeture en cours de chargement : on garde ce qui est déjà lu.
        self.shared.save();
    }
}

fn nanos(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_nanos() as u64)
}

fn stamp(path: &Path) -> Option<Stamp> {
    let file = fs::metadata(path).ok()?;
    let folder = path.parent().and_then(|dir| fs::metadata(dir).ok());
    Some((nanos(&file), file.len(), folder.as_ref().map_or(0, nanos)))
}

impl Shared {
    fn load(&self, path: PathBuf, events: &mpsc::Sender<TrackMetadataEvent>) {
        let stamp = stamp(&path);
        if let Some(loaded) = stamp.and_then(|stamp| self.cached(&path, stamp)) {
            let result = Ok(loaded);
            let _ = events.send(TrackMetadataEvent { path, result });
            return;
        }
        let metadata = match read_audio_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                let result = Err(error.to_string());
                let _ = events.send(TrackMetadataEvent { path, result });
                return;
            }
        };
        let bytes = metadata.cover_art.clone();
        let display = TrackDisplayMetadata::from(metadata);
        let key = bytes.as_ref().map(|bytes| {
            let mut hasher = DefaultHasher::new();
            bytes.hash(&mut hasher);
            hasher.finish()
        });
        let mut thumbnail = None;
        if let (Some(key), Some(bytes)) = (key, bytes) {
            let cell = self.cell(key);
            if cell.get().is_none() {
                // Les textes d'abord : la liste se remplit sans attendre.
                let _ = events.send(TrackMetadataEvent {
                    path: path.clone(),
                    result: Ok(LoadedTrackMetadata {
                        display: display.clone(),
                        cover_thumbnail: None,
                        cover_key: None,
                        cover_error: None,
                        cover_pending: true,
                    }),
                });
            }
            thumbnail = Some(
                cell.get_or_init(|| self.make_thumbnail(key, &bytes))
                    .clone(),
            );
        }
        let cover_error = thumbnail.as_ref().and_then(|t| t.as_ref().err().cloned());
        let cover_thumbnail = thumbnail.and_then(Result::ok);
        if let (Some(stamp), Some(name)) = (stamp, path.to_str()) {
            let entry = Entry {
                stamp,
                title: display.title.clone(),
                artist: display.artist.clone(),
                album: display.album.clone(),
                duration: display.duration.map(|d| d.as_secs_f64()),
                cover: key.filter(|_| cover_thumbnail.is_some()),
                cover_error: cover_error.clone(),
            };
            self.index().insert(name.to_owned(), entry);
            self.changed.store(true, Ordering::Release);
        }
        let _ = events.send(TrackMetadataEvent {
            path,
            result: Ok(LoadedTrackMetadata {
                display,
                cover_key: key.filter(|_| cover_thumbnail.is_some()),
                cover_thumbnail,
                cover_error,
                cover_pending: false,
            }),
        });
    }

    fn index(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cell(&self, key: u64) -> Arc<OnceLock<Thumbnail>> {
        let mut thumbnails = self
            .thumbnails
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(thumbnails.entry(key).or_default())
    }

    fn cached(&self, path: &Path, stamp: Stamp) -> Option<LoadedTrackMetadata> {
        let entry = self.index().get(path.to_str()?)?.clone();
        if entry.stamp != stamp {
            return None;
        }
        let cover_thumbnail = match entry.cover {
            // Vignette effacée : on relit le fichier.
            Some(key) => Some(
                self.cell(key)
                    .get()
                    .cloned()
                    .or_else(|| {
                        let thumbnail = Arc::new(self.read_thumbnail(key)?);
                        Some(self.cell(key).get_or_init(|| Ok(thumbnail)).clone())
                    })?
                    .ok()?,
            ),
            None => None,
        };
        Some(LoadedTrackMetadata {
            display: TrackDisplayMetadata {
                title: entry.title,
                artist: entry.artist,
                album: entry.album,
                duration: entry
                    .duration
                    .and_then(|d| Duration::try_from_secs_f64(d).ok()),
            },
            cover_thumbnail,
            cover_key: entry.cover,
            cover_error: entry.cover_error,
            cover_pending: false,
        })
    }

    /// Fichier d'une vignette : largeur, hauteur puis pixels RGBA.
    fn thumbnail_path(&self, key: u64) -> Option<PathBuf> {
        Some(self.directory.as_ref()?.join(format!("{key:016x}.rgba")))
    }

    fn read_thumbnail(&self, key: u64) -> Option<CoverArtThumbnail> {
        let bytes = fs::read(self.thumbnail_path(key)?).ok()?;
        let side = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let size = [side(0)? as usize, side(4)? as usize];
        let rgba = bytes.get(8..)?.to_vec();
        (rgba.len() == size[0].checked_mul(size[1])?.checked_mul(4)?)
            .then_some(CoverArtThumbnail { size, rgba })
    }

    fn make_thumbnail(&self, key: u64, bytes: &[u8]) -> Thumbnail {
        if let Some(thumbnail) = self.read_thumbnail(key) {
            return Ok(Arc::new(thumbnail));
        }
        let thumbnail = decode_cover_art_thumbnail(bytes).map_err(|error| error.to_string())?;
        if let Some(path) = self.thumbnail_path(key) {
            let mut data = Vec::with_capacity(8 + thumbnail.rgba.len());
            for side in thumbnail.size {
                data.extend_from_slice(&(side as u32).to_le_bytes());
            }
            data.extend_from_slice(&thumbnail.rgba);
            // Un cache qui ne s'écrit pas n'empêche rien.
            let _ = path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(path, data));
        }
        Ok(Arc::new(thumbnail))
    }

    fn save(&self) {
        let Some(directory) = &self.directory else {
            return;
        };
        if !self.changed.swap(false, Ordering::AcqRel) {
            return;
        }
        // Le verrou reste pris pendant l'écriture : un seul fil écrit à la fois.
        let index = self.index();
        let Ok(bytes) = serde_json::to_vec(&*index) else {
            return;
        };
        let temporary = directory.join("index.tmp");
        let _ = fs::create_dir_all(directory)
            .and_then(|()| fs::write(&temporary, bytes))
            .and_then(|()| fs::rename(&temporary, directory.join("index.json")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn last_event(loader: &TrackMetadataLoader) -> LoadedTrackMetadata {
        loop {
            let event = loader.events.recv_timeout(Duration::from_secs(5)).unwrap();
            let loaded = event.result.unwrap();
            if !loaded.cover_pending {
                return loaded;
            }
        }
    }

    #[test]
    fn a_second_launch_reads_the_cache_and_a_changed_file_is_reread() {
        let root = std::env::temp_dir().join(format!("solarsound-cache-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // Le cache est hors du dossier de musique, comme dans l'application.
        fs::create_dir_all(root.join("musique")).unwrap();
        let track = root.join("musique").join("piste.wav");
        // En-tête WAV minimal : mono, 8 kHz, 16 bits, sans données.
        let mut wav = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        wav.extend_from_slice(b"\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0");
        fs::write(&track, &wav).unwrap();
        let cache = root.join("cache");

        let first = TrackMetadataLoader::new(Some(cache.clone())).unwrap();
        first.request(track.clone()).unwrap();
        assert_eq!(last_event(&first).display.title, "piste");
        drop(first);

        let index = fs::read_to_string(cache.join("index.json")).unwrap();
        fs::write(
            cache.join("index.json"),
            index.replace("\"piste\"", "\"depuis le cache\""),
        )
        .unwrap();
        let second = TrackMetadataLoader::new(Some(cache)).unwrap();
        second.request(track.clone()).unwrap();
        assert_eq!(last_event(&second).display.title, "depuis le cache");

        wav.extend_from_slice(b"\0\0");
        fs::write(&track, &wav).unwrap();
        second.request(track).unwrap();
        assert_eq!(last_event(&second).display.title, "piste");
        drop(second);
        fs::remove_dir_all(root).unwrap();
    }
}

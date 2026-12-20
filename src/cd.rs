//! Lecture des CD audio (CDDA).
//!
//! Principe : une piste de CD est exposée à Symphonia comme un **faux fichier
//! WAV** (en-tête de 44 octets + PCM 16 bits stéréo 44,1 kHz lu à la demande
//! sur le disque). Le décodeur existant (`audio.rs`) n'a donc rien à savoir du
//! CD : durée, lecture et seek fonctionnent comme pour n'importe quel WAV.
//!
//! Une piste de CD est identifiée dans la file par une adresse
//! `cdda:///D:/track/3` (même format que la version Python).
//!
//! La lecture est **directe** (comme en Python) : le disque n'est lu qu'au
//! rythme de l'écoute, jamais en avance. L'intensité de la barre de
//! progression est calculée sur les secteurs au moment où la lecture les
//! récupère : la barre se remplit donc au fur et à mesure de l'écoute, sans
//! lecture supplémentaire (donc sans disque qui s'emballe).

use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use symphonia::core::io::MediaSource;

/// Octets par secteur CDDA (588 échantillons stéréo 16 bits).
pub const CD_SECTOR_BYTES: usize = 2352;
/// Secteurs par seconde de musique.
pub const CD_SECTORS_PER_SECOND: u32 = 75;
pub const CD_SAMPLE_RATE: u32 = 44_100;
const WAV_HEADER_LEN: usize = 44;
/// Nombre maximal de secteurs par requête (limite de l'IOCTL : ~64 Kio).
const MAX_SECTORS_PER_READ: u32 = 27;
const CD_URI_PREFIX: &str = "cdda:///";

// ───────────────────────── Adresses de pistes ─────────────────────────

/// Construit l'adresse stable d'une piste : `cdda:///D:/track/3`.
pub fn make_cd_uri(drive: char, track: u8) -> String {
    format!(
        "{CD_URI_PREFIX}{}:/track/{track}",
        drive.to_ascii_uppercase()
    )
}

/// Découpe `cdda:///D:/track/3` en (`'D'`, `3`).
pub fn parse_cd_uri(uri: &str) -> Option<(char, u8)> {
    let rest = uri.strip_prefix(CD_URI_PREFIX)?;
    let mut parts = rest.split('/');
    let drive = parts.next()?;
    let keyword = parts.next()?;
    let number = parts.next()?;
    if parts.next().is_some() || keyword != "track" {
        return None;
    }
    let mut drive_chars = drive.chars();
    let letter = drive_chars.next()?;
    if !letter.is_ascii_alphabetic() || drive_chars.as_str() != ":" {
        return None;
    }
    let track: u8 = number.parse().ok()?;
    (track > 0).then_some((letter.to_ascii_uppercase(), track))
}

/// Version `Path` de [`parse_cd_uri`] (la file de lecture stocke des `PathBuf`).
pub fn parse_cd_path(path: &Path) -> Option<(char, u8)> {
    parse_cd_uri(path.to_str()?)
}

pub fn is_cd_path(path: &Path) -> bool {
    parse_cd_path(path).is_some()
}

/// Libellé affiché tant qu'aucune métadonnée n'est connue : « Piste 03 (D:) ».
pub fn cd_track_label(path: &Path) -> Option<String> {
    parse_cd_path(path).map(|(drive, track)| format!("Piste {track:02} ({drive}:)"))
}

// ───────────────────────── Lecture des secteurs ─────────────────────────

/// Source de secteurs CDDA bruts. Implémentée par le lecteur Windows ; les
/// tests utilisent un faux disque en mémoire.
pub trait SectorReader: Send {
    /// Lit `count` secteurs à partir du secteur logique `lba` dans `out`
    /// (au moins `count * 2352` octets) et renvoie le nombre d'octets lus.
    fn read_sectors(&mut self, lba: i64, count: u32, out: &mut [u8]) -> io::Result<usize>;
}

type ReaderFactory = Arc<dyn Fn() -> io::Result<Box<dyn SectorReader>> + Send + Sync>;

/// Position d'une piste sur le disque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackLayout {
    pub start_lba: i64,
    pub sectors: u32,
}

impl TrackLayout {
    pub fn data_len(&self) -> u64 {
        u64::from(self.sectors) * CD_SECTOR_BYTES as u64
    }

    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(f64::from(self.sectors) / f64::from(CD_SECTORS_PER_SECOND))
    }
}

/// Sommaire (TOC) brut d'un disque, au format attendu par les bases de
/// métadonnées en ligne (MusicBrainz, CUETools) : offsets en frames de 1/75 s
/// **incluant** le décalage standard de 150 frames du lead-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CdToc {
    pub first_track: u8,
    /// Début de chaque piste (une entrée par piste, dans l'ordre).
    pub track_offsets: Vec<i64>,
    /// Nibble « Control » de chaque piste : le bit 0x04 indique une piste de données.
    pub track_controls: Vec<u8>,
    pub leadout_offset: i64,
}

/// Informations sur une piste audio pour l'interface.
#[derive(Clone, Debug, PartialEq)]
pub struct CdTrackInfo {
    pub number: u8,
    pub duration: Duration,
}

/// En-tête WAV (PCM 16 bits stéréo 44,1 kHz) pour `data_len` octets de PCM.
fn wav_header(data_len: u32) -> [u8; WAV_HEADER_LEN] {
    let mut header = [0u8; WAV_HEADER_LEN];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    header[22..24].copy_from_slice(&2u16.to_le_bytes()); // stéréo
    header[24..28].copy_from_slice(&CD_SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(CD_SAMPLE_RATE * 4).to_le_bytes()); // octets/s
    header[32..34].copy_from_slice(&4u16.to_le_bytes()); // octets/frame
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_len.to_le_bytes());
    header
}

// ───────────────────────── Piste ouverte ─────────────────────────

/// Frames stéréo par secteur CDDA (une fenêtre d'analyse = un secteur).
const FRAMES_PER_SECTOR: usize = CD_SECTOR_BYTES / 4;

/// État partagé d'une piste ouverte : sa position sur le disque et l'énergie
/// des secteurs déjà lus. La lecture se fait **en direct**, comme en Python :
/// le disque n'est lu qu'au rythme de l'écoute. Les niveaux d'intensité sont
/// calculés sur les secteurs au moment où la lecture les récupère, donc sans
/// aucune lecture supplémentaire du disque.
pub struct CdTrack {
    layout: TrackLayout,
    factory: ReaderFactory,
    /// Énergie moyenne (amplitude²) de chaque secteur ; NaN = pas encore lu.
    sector_energy: Mutex<Vec<f32>>,
}

impl CdTrack {
    fn new(layout: TrackLayout, factory: ReaderFactory) -> Arc<Self> {
        Arc::new(Self {
            layout,
            factory,
            sector_energy: Mutex::new(vec![f32::NAN; layout.sectors as usize]),
        })
    }

    pub fn layout(&self) -> TrackLayout {
        self.layout
    }

    /// Source Symphonia pour cette piste.
    pub fn source(self: &Arc<Self>) -> CdWavSource {
        CdWavSource {
            track: Arc::clone(self),
            reader: Mutex::new(None),
            header: wav_header(self.layout.data_len() as u32),
            position: 0,
            total_len: WAV_HEADER_LEN as u64 + self.layout.data_len(),
            cache: Vec::new(),
            cache_start: 0,
            cache_sectors: 0,
        }
    }

    /// Mesure l'énergie des secteurs `first_sector..` à partir de leur PCM.
    fn record_sectors(&self, first_sector: u32, pcm: &[u8]) {
        let Ok(mut energy) = self.sector_energy.lock() else {
            return;
        };
        for (offset, sector) in pcm.chunks_exact(CD_SECTOR_BYTES).enumerate() {
            let mut sum = 0.0_f32;
            for frame in sector.chunks_exact(4) {
                let left = f32::from(i16::from_le_bytes([frame[0], frame[1]]).saturating_abs());
                let right = f32::from(i16::from_le_bytes([frame[2], frame[3]]).saturating_abs());
                let mono = (left + right) / 2.0 / 32768.0;
                sum += mono * mono;
            }
            if let Some(slot) = energy.get_mut(first_sector as usize + offset) {
                *slot = sum / FRAMES_PER_SECTOR as f32;
            }
        }
    }

    /// `count` niveaux d'intensité (0.0..=1.0) sur la piste entière, d'après les
    /// secteurs déjà lus ; les parties pas encore écoutées valent 0. Renvoie un
    /// vecteur vide tant qu'aucun secteur n'a été lu.
    pub fn levels(&self, count: usize) -> Vec<f32> {
        let Ok(energy) = self.sector_energy.lock() else {
            return Vec::new();
        };
        let total = energy.len();
        if total == 0 || count == 0 || energy.iter().all(|value| value.is_nan()) {
            return Vec::new();
        }
        let mut levels: Vec<f32> = (0..count)
            .map(|bucket| {
                let start = bucket * total / count;
                let end = ((bucket + 1) * total / count).clamp(start + 1, total);
                let known: Vec<f32> = energy[start.min(total - 1)..end]
                    .iter()
                    .copied()
                    .filter(|value| !value.is_nan())
                    .collect();
                if known.is_empty() {
                    0.0
                } else {
                    (known.iter().sum::<f32>() / known.len() as f32).sqrt()
                }
            })
            .collect();
        let peak = levels.iter().copied().fold(1e-6_f32, f32::max);
        for level in &mut levels {
            *level = (*level / peak).clamp(0.0, 1.0);
        }
        levels
    }
}

fn read_with_retry(
    reader: &mut dyn SectorReader,
    lba: i64,
    count: u32,
    out: &mut [u8],
) -> io::Result<()> {
    let wanted = count as usize * CD_SECTOR_BYTES;
    let mut last_error = None;
    for _ in 0..3 {
        match reader.read_sectors(lba, count, out) {
            Ok(read) if read >= wanted => return Ok(()),
            Ok(read) => {
                last_error = Some(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("lecture CD incomplète au secteur {lba} ({read}/{wanted} octets)"),
                ));
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::other("lecture CD impossible")))
}

// ───────────────────────── Source Symphonia ─────────────────────────

/// Faux fichier WAV d'une piste de CD (voir l'en-tête du module).
pub struct CdWavSource {
    track: Arc<CdTrack>,
    /// Dans un `Mutex` uniquement pour rendre la source `Sync` (exigé par
    /// Symphonia) ; il n'est jamais disputé.
    reader: Mutex<Option<Box<dyn SectorReader>>>,
    header: [u8; WAV_HEADER_LEN],
    position: u64,
    total_len: u64,
    /// Derniers secteurs lus sur le disque.
    cache: Vec<u8>,
    cache_start: u32,
    cache_sectors: u32,
}

impl CdWavSource {
    /// Lit sur le disque le bloc de secteurs qui commence à `sector`.
    fn fill_cache(&mut self, sector: u32) -> io::Result<()> {
        let reader_slot = self
            .reader
            .get_mut()
            .map_err(|_| io::Error::other("lecteur CD empoisonné"))?;
        if reader_slot.is_none() {
            *reader_slot = Some((self.track.factory)()?);
        }
        let layout = self.track.layout;
        let count = MAX_SECTORS_PER_READ.min(layout.sectors - sector);
        self.cache.resize(count as usize * CD_SECTOR_BYTES, 0);
        let reader = reader_slot
            .as_mut()
            .ok_or_else(|| io::Error::other("lecteur CD indisponible"))?;
        read_with_retry(
            reader.as_mut(),
            layout.start_lba + i64::from(sector),
            count,
            &mut self.cache,
        )?;
        self.cache_start = sector;
        self.cache_sectors = count;
        self.track.record_sectors(sector, &self.cache);
        Ok(())
    }
}

impl Read for CdWavSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut written = 0;
        if self.position < WAV_HEADER_LEN as u64 {
            let start = self.position as usize;
            let count = buf.len().min(WAV_HEADER_LEN - start);
            buf[..count].copy_from_slice(&self.header[start..start + count]);
            self.position += count as u64;
            written = count;
        }
        while written < buf.len() && self.position < self.total_len {
            let data_position = self.position - WAV_HEADER_LEN as u64;
            let sector = (data_position / CD_SECTOR_BYTES as u64) as u32;
            let in_cache =
                sector >= self.cache_start && sector < self.cache_start + self.cache_sectors;
            if !in_cache {
                self.fill_cache(sector)?;
            }
            let cache_offset =
                (data_position - u64::from(self.cache_start) * CD_SECTOR_BYTES as u64) as usize;
            let count = (buf.len() - written).min(self.cache.len() - cache_offset);
            buf[written..written + count]
                .copy_from_slice(&self.cache[cache_offset..cache_offset + count]);
            written += count;
            self.position += count as u64;
        }
        Ok(written)
    }
}

impl Seek for CdWavSource {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let new_position = match target {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
            SeekFrom::End(delta) => i128::from(self.total_len) + i128::from(delta),
        };
        if new_position < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek avant le début de la piste",
            ));
        }
        self.position = new_position as u64;
        Ok(self.position)
    }
}

impl MediaSource for CdWavSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.total_len)
    }
}

// ───────────────────────── API publique ─────────────────────────

/// Dernière piste ouverte : (lecteur, numéro de piste, état partagé).
type SharedTrack = Option<(char, u8, Arc<CdTrack>)>;

fn current_track() -> &'static Mutex<SharedTrack> {
    static CURRENT: OnceLock<Mutex<SharedTrack>> = OnceLock::new();
    CURRENT.get_or_init(|| Mutex::new(None))
}

/// Ouvre une piste. Rouvrir la même piste (même disque) réutilise l'état, donc
/// l'intensité déjà mesurée reste affichée. Seule la dernière piste est gardée.
pub fn open_cd_track(drive: char, track: u8) -> io::Result<Arc<CdTrack>> {
    let layout = platform::track_layout(drive, track)?;
    let mut current = current_track()
        .lock()
        .map_err(|_| io::Error::other("cache CD empoisonné"))?;
    if let Some((cached_drive, cached_track, cached)) = current.as_ref() {
        if *cached_drive == drive && *cached_track == track && cached.layout == layout {
            return Ok(Arc::clone(cached));
        }
    }
    let opened = CdTrack::new(layout, platform::reader_factory(drive));
    *current = Some((drive, track, Arc::clone(&opened)));
    Ok(opened)
}

/// Source Symphonia de la piste `track` du lecteur `drive`.
pub fn open_cd_source(drive: char, track: u8) -> io::Result<CdWavSource> {
    Ok(open_cd_track(drive, track)?.source())
}

/// Niveaux d'intensité déjà connus de la piste en cours de lecture (vide si ce
/// n'est pas la dernière piste ouverte ou si rien n'a encore été lu).
pub fn cd_levels(drive: char, track: u8, count: usize) -> Vec<f32> {
    let Ok(current) = current_track().lock() else {
        return Vec::new();
    };
    match current.as_ref() {
        Some((cached_drive, cached_track, cached))
            if *cached_drive == drive && *cached_track == track =>
        {
            cached.levels(count)
        }
        _ => Vec::new(),
    }
}

/// Lettres des lecteurs de CD/DVD présents.
pub fn cd_drives() -> Vec<char> {
    platform::drives()
}

/// Sommaire brut du disque inséré (pour la recherche de métadonnées).
pub fn read_cd_toc(drive: char) -> io::Result<CdToc> {
    platform::read_cd_toc(drive)
}

/// Pistes audio (les pistes de données sont ignorées) du disque inséré.
pub fn list_audio_tracks(drive: char) -> io::Result<Vec<CdTrackInfo>> {
    platform::audio_tracks(drive)
}

// ───────────────────────── Windows ─────────────────────────

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    const OPEN_EXISTING: u32 = 3;
    const DRIVE_CDROM: u32 = 5;
    const IOCTL_CDROM_READ_TOC: u32 = 0x0002_4000;
    const IOCTL_CDROM_RAW_READ: u32 = 0x0002_403E;
    /// `TrackMode` = CDDA dans `RAW_READ_INFO`.
    const TRACK_MODE_CDDA: u32 = 2;
    /// Les secteurs « logiques » de `DiskOffset` font 2048 octets.
    const LOGICAL_SECTOR_BYTES: i64 = 2048;
    /// Décalage standard du lead-in dans les adresses MSF de la TOC.
    const LEAD_IN_FRAMES: i64 = 150;

    struct Device(HANDLE);

    // Le handle n'est utilisé que par un thread à la fois (chaque lecteur a le
    // sien) ; il est simplement déplacé entre threads.
    unsafe impl Send for Device {}

    impl Device {
        fn open(drive: char) -> io::Result<Self> {
            let path: Vec<u16> = format!("\\\\.\\{}:", drive.to_ascii_uppercase())
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY : `path` est une chaîne UTF-16 terminée par un zéro qui
            // vit pendant tout l'appel ; les autres arguments sont des
            // constantes ou des pointeurs nuls autorisés par l'API.
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    0,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        fn control(&self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
            let mut returned = 0u32;
            let input_ptr = if input.is_empty() {
                null()
            } else {
                input.as_ptr().cast()
            };
            // SAFETY : les pointeurs et longueurs viennent de tranches valides
            // pour toute la durée de l'appel (appel synchrone, sans OVERLAPPED).
            let ok = unsafe {
                DeviceIoControl(
                    self.0,
                    code,
                    input_ptr,
                    input.len() as u32,
                    output.as_mut_ptr().cast(),
                    output.len() as u32,
                    &mut returned,
                    null_mut(),
                )
            };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(returned as usize)
            }
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY : le handle a été ouvert par `CreateFileW` et n'est fermé
            // qu'ici.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct WindowsReader(Device);

    impl SectorReader for WindowsReader {
        fn read_sectors(&mut self, lba: i64, count: u32, out: &mut [u8]) -> io::Result<usize> {
            // RAW_READ_INFO { DiskOffset: i64, SectorCount: u32, TrackMode: u32 }
            let mut request = [0u8; 16];
            request[0..8].copy_from_slice(&(lba * LOGICAL_SECTOR_BYTES).to_le_bytes());
            request[8..12].copy_from_slice(&count.to_le_bytes());
            request[12..16].copy_from_slice(&TRACK_MODE_CDDA.to_le_bytes());
            let wanted = count as usize * CD_SECTOR_BYTES;
            self.0
                .control(IOCTL_CDROM_RAW_READ, &request, &mut out[..wanted])
        }
    }

    pub fn reader_factory(drive: char) -> ReaderFactory {
        Arc::new(move || Ok(Box::new(WindowsReader(Device::open(drive)?)) as Box<dyn SectorReader>))
    }

    pub fn drives() -> Vec<char> {
        // SAFETY : appels sans argument pointeur.
        let mask = unsafe { GetLogicalDrives() };
        (0..26u32)
            .filter(|index| mask & (1 << index) != 0)
            .map(|index| (b'A' + index as u8) as char)
            .filter(|letter| {
                let root: Vec<u16> = format!("{letter}:\\")
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                // SAFETY : `root` est terminée par un zéro.
                unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_CDROM }
            })
            .collect()
    }

    struct TocEntry {
        number: u8,
        control: u8,
        is_data: bool,
        lba: i64,
    }

    /// Entrées de la TOC, **lead-out compris** comme dernière entrée.
    fn read_toc(drive: char) -> io::Result<Vec<TocEntry>> {
        let device = Device::open(drive)?;
        let mut toc = [0u8; 804];
        device.control(IOCTL_CDROM_READ_TOC, &[], &mut toc)?;
        let (first, last) = (toc[2], toc[3]);
        if first == 0 || last < first || usize::from(last - first) + 2 > 100 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "table des pistes du CD invalide",
            ));
        }
        // TRACK_DATA : [réservé][Control(bas) | Adr(haut)][n° piste][réservé]
        // suivi de l'adresse [réservé][minutes][secondes][frames].
        let entry = |index: usize| {
            let offset = 4 + index * 8;
            let (minutes, seconds, frames) = (toc[offset + 5], toc[offset + 6], toc[offset + 7]);
            let lba = (i64::from(minutes) * 60 + i64::from(seconds)) * 75 + i64::from(frames)
                - LEAD_IN_FRAMES;
            (toc[offset + 1] & 0x0F, lba)
        };
        let mut entries = Vec::new();
        for (index, number) in (first..=last).enumerate() {
            let (control, lba) = entry(index);
            entries.push(TocEntry {
                number,
                control,
                is_data: control & 0x04 != 0,
                lba,
            });
        }
        let (_, leadout) = entry(usize::from(last - first) + 1);
        entries.push(TocEntry {
            number: 0xAA,
            control: 0,
            is_data: true,
            lba: leadout,
        });
        Ok(entries)
    }

    pub fn track_layout(drive: char, track: u8) -> io::Result<TrackLayout> {
        let entries = read_toc(drive)?;
        let position = entries
            .iter()
            .position(|entry| entry.number == track && entry.number != 0xAA)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("piste CD {track} introuvable"),
                )
            })?;
        if entries[position].is_data {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("la piste {track} est une piste de données"),
            ));
        }
        let start_lba = entries[position].lba;
        let sectors = entries[position + 1].lba - start_lba;
        if sectors <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("piste CD vide : {track}"),
            ));
        }
        Ok(TrackLayout {
            start_lba,
            sectors: sectors as u32,
        })
    }

    pub fn read_cd_toc(drive: char) -> io::Result<CdToc> {
        let entries = read_toc(drive)?;
        let (leadout, tracks) = entries
            .split_last()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "TOC vide"))?;
        Ok(CdToc {
            first_track: tracks.first().map_or(1, |entry| entry.number),
            track_offsets: tracks
                .iter()
                .map(|entry| entry.lba + LEAD_IN_FRAMES)
                .collect(),
            track_controls: tracks.iter().map(|entry| entry.control).collect(),
            leadout_offset: leadout.lba + LEAD_IN_FRAMES,
        })
    }

    pub fn audio_tracks(drive: char) -> io::Result<Vec<CdTrackInfo>> {
        let entries = read_toc(drive)?;
        Ok(entries
            .windows(2)
            .filter(|pair| !pair[0].is_data && pair[1].lba > pair[0].lba)
            .map(|pair| CdTrackInfo {
                number: pair[0].number,
                duration: TrackLayout {
                    start_lba: pair[0].lba,
                    sectors: (pair[1].lba - pair[0].lba) as u32,
                }
                .duration(),
            })
            .collect())
    }
}

// ───────────────────────── Autres plateformes ─────────────────────────

#[cfg(not(windows))]
mod platform {
    use super::*;

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "la lecture de CD audio est disponible uniquement sous Windows",
        )
    }

    pub fn reader_factory(_drive: char) -> ReaderFactory {
        Arc::new(|| Err(unsupported()))
    }

    pub fn drives() -> Vec<char> {
        Vec::new()
    }

    pub fn track_layout(_drive: char, _track: u8) -> io::Result<TrackLayout> {
        Err(unsupported())
    }

    pub fn audio_tracks(_drive: char) -> io::Result<Vec<CdTrackInfo>> {
        Err(unsupported())
    }

    pub fn read_cd_toc(_drive: char) -> io::Result<CdToc> {
        Err(unsupported())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Faux disque : le secteur `n` est rempli d'octets valant `n % 251` (de plus
    /// en plus fort tant que `n < 128`).
    pub(crate) struct FakeDisc {
        pub reads: Arc<AtomicU32>,
    }

    impl SectorReader for FakeDisc {
        fn read_sectors(&mut self, lba: i64, count: u32, out: &mut [u8]) -> io::Result<usize> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            for index in 0..count as usize {
                let sector = lba as usize + index;
                out[index * CD_SECTOR_BYTES..(index + 1) * CD_SECTOR_BYTES]
                    .fill((sector % 251) as u8);
            }
            Ok(count as usize * CD_SECTOR_BYTES)
        }
    }

    /// Piste factice de `sectors` secteurs ; renvoie le compteur de lectures.
    pub(crate) fn fake_track(sectors: u32) -> (Arc<CdTrack>, Arc<AtomicU32>) {
        let reads = Arc::new(AtomicU32::new(0));
        let factory_reads = Arc::clone(&reads);
        let factory: ReaderFactory = Arc::new(move || {
            Ok(Box::new(FakeDisc {
                reads: Arc::clone(&factory_reads),
            }) as Box<dyn SectorReader>)
        });
        let layout = TrackLayout {
            start_lba: 20,
            sectors,
        };
        (CdTrack::new(layout, factory), reads)
    }

    #[test]
    fn builds_and_parses_cd_addresses() {
        assert_eq!(make_cd_uri('d', 3), "cdda:///D:/track/3");
        assert_eq!(parse_cd_uri("cdda:///D:/track/3"), Some(('D', 3)));
        assert_eq!(parse_cd_uri("cdda:///e:/track/12"), Some(('E', 12)));
        assert_eq!(parse_cd_uri("cdda:///D:/track/0"), None);
        assert_eq!(parse_cd_uri("cdda:///D:/piste/3"), None);
        assert_eq!(parse_cd_uri("cdda:///D:/track/3/x"), None);
        assert_eq!(parse_cd_uri("D:\\musique\\a.mp3"), None);
        assert_eq!(
            cd_track_label(Path::new("cdda:///D:/track/3")).as_deref(),
            Some("Piste 03 (D:)")
        );
    }

    #[test]
    fn wav_header_describes_cd_audio() {
        let header = wav_header(2352 * 10);
        assert_eq!(&header[0..4], b"RIFF");
        assert_eq!(&header[8..16], b"WAVEfmt ");
        assert_eq!(
            u32::from_le_bytes(header[24..28].try_into().unwrap()),
            44_100
        );
        assert_eq!(u16::from_le_bytes(header[22..24].try_into().unwrap()), 2);
        assert_eq!(
            u32::from_le_bytes(header[40..44].try_into().unwrap()),
            23_520
        );
    }

    #[test]
    fn source_reads_header_then_audio_across_sector_boundaries() {
        let (track, reads) = fake_track(4);
        let mut source = track.source();
        assert_eq!(source.byte_len(), Some(44 + 4 * 2352));
        let mut all = Vec::new();
        source.read_to_end(&mut all).expect("lecture");
        assert_eq!(all.len(), 44 + 4 * 2352);
        assert_eq!(&all[0..4], b"RIFF");
        for sector in 0..4usize {
            let start = 44 + sector * 2352;
            let expected = ((20 + sector) % 251) as u8;
            assert!(all[start..start + 2352]
                .iter()
                .all(|&byte| byte == expected));
        }
        // Lecture directe : un seul bloc demandé au disque, rien d'avance.
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn source_only_reads_the_disc_where_playback_goes() {
        let (track, reads) = fake_track(200);
        let mut source = track.source();
        let mut buffer = [0u8; 4096];
        source.read_exact(&mut buffer).expect("lecture");
        // Un seul bloc de 27 secteurs : pas de lecture anticipée de la piste.
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn source_seeks_into_the_middle_of_a_sector() {
        let (track, _) = fake_track(4);
        let mut source = track.source();
        let target = 44 + 2352 + 2350;
        source.seek(SeekFrom::Start(target)).expect("seek");
        let mut bytes = [0u8; 4];
        source.read_exact(&mut bytes).expect("lecture");
        // 2 derniers octets du secteur 1, 2 premiers du secteur 2.
        assert_eq!(bytes, [21, 21, 22, 22]);
        assert!(source.seek(SeekFrom::Current(-1_000_000)).is_err());
    }

    #[test]
    fn levels_grow_as_playback_reads_sectors() {
        let (track, _) = fake_track(60);
        assert!(track.levels(6).is_empty(), "rien lu : pas de niveaux");
        let mut source = track.source();
        // Lire seulement le début (un bloc de 27 secteurs sur 60).
        let mut buffer = vec![0u8; 44 + 2352];
        source.read_exact(&mut buffer).expect("lecture");
        let partial = track.levels(6);
        assert_eq!(partial.len(), 6);
        assert!(partial[0] > 0.0 && partial[5] == 0.0);
        // Lire le reste : tous les segments connus, croissants (le fake disque
        // est de plus en plus fort), le dernier est le plus fort.
        let mut rest = Vec::new();
        source.read_to_end(&mut rest).expect("lecture");
        let full = track.levels(6);
        assert!(full.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!((full[5] - 1.0).abs() < 1e-6);
    }
}

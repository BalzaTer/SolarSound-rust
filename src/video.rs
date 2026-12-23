//! Lecture vidéo par **ffmpeg** (sous-processus).
//!
//! - Le **son** passe par le moteur audio de SolarSound (spatialisation 5.1,
//!   égaliseur, volume…) : ffmpeg décode la piste audio et la renvoie sous la
//!   forme d'un flux WAV que le moteur lit comme n'importe quel fichier
//!   ([`FfmpegAudio`]). Un déplacement dans la vidéo = on relance ffmpeg à la
//!   nouvelle position (le moteur fait déjà ainsi pour tous ses fichiers).
//! - Les **images** arrivent en RGBA brut depuis un second sous-processus
//!   ([`FrameStream`]). C'est l'interface qui choisit l'image à afficher d'après
//!   la position du moteur audio : le son est l'horloge, comme dans la version
//!   Python.
//!
//! ffmpeg doit être installé (dans le PATH) ou posé à côté de l'exécutable.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use symphonia::core::io::MediaSource;

/// Extensions de fichiers vidéo reconnues.
pub const VIDEO_EXTENSIONS: [&str; 12] = [
    "mp4", "mkv", "avi", "mov", "wmv", "m4v", "flv", "webm", "ts", "m2ts", "mpg", "mpeg",
];

/// Fréquence d'échantillonnage du son renvoyé au moteur audio.
const AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Largeur maximale des images décodées (au-delà, ffmpeg réduit).
pub const DEFAULT_MAX_WIDTH: u32 = 1280;
/// Images d'avance au maximum entre ffmpeg et l'affichage.
const FRAME_QUEUE: usize = 6;

pub fn is_video_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            VIDEO_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        })
}

// ───────────────────────── Outils ffmpeg ─────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FfmpegTools {
    pub ffmpeg: PathBuf,
    /// Absent : les informations du fichier sont lues avec `ffmpeg -i`.
    pub ffprobe: Option<PathBuf>,
}

fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

/// Premier dossier (exécutable, sous-dossier `ffmpeg`, puis PATH) contenant `name`.
fn find_executable(name: &str) -> Option<PathBuf> {
    let file = executable_name(name);
    let mut folders: Vec<PathBuf> = Vec::new();
    if let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        folders.push(folder.join("ffmpeg"));
        folders.push(folder.join("ffmpeg").join("bin"));
        folders.push(folder);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        folders.extend(std::env::split_paths(&paths));
    }
    folders
        .into_iter()
        .map(|folder| folder.join(&file))
        .find(|candidate| candidate.is_file())
}

impl FfmpegTools {
    /// Cherche ffmpeg (une fois par exécution).
    pub fn locate() -> Option<Self> {
        static TOOLS: OnceLock<Option<FfmpegTools>> = OnceLock::new();
        TOOLS
            .get_or_init(|| {
                Some(Self {
                    ffmpeg: find_executable("ffmpeg")?,
                    ffprobe: find_executable("ffprobe"),
                })
            })
            .clone()
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        #[cfg(windows)]
        {
            // Pas de fenêtre de console qui clignote à chaque lancement.
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command.stdin(Stdio::null());
        command
    }
}

/// Message affiché quand ffmpeg est introuvable.
pub const FFMPEG_MISSING_MESSAGE: &str =
    "ffmpeg est introuvable : installe-le (par exemple « winget install ffmpeg ») \
ou place ffmpeg.exe et ffprobe.exe à côté de solarsound.exe";

// ───────────────────────── Informations du fichier ─────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub duration: Duration,
    /// Taille de l'image **après** rotation éventuelle (vidéos de téléphone).
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub audio_channels: u16,
}

fn parse_fraction(text: &str) -> Option<f64> {
    let (numerator, denominator) = text.split_once('/')?;
    let (numerator, denominator): (f64, f64) = (numerator.parse().ok()?, denominator.parse().ok()?);
    (denominator > 0.0 && numerator > 0.0).then(|| numerator / denominator)
}

/// Informations d'après la sortie JSON de `ffprobe`.
fn info_from_ffprobe(json: &Value) -> Option<VideoInfo> {
    let streams = json["streams"].as_array()?;
    let video = streams.iter().find(|stream| {
        stream["codec_type"] == "video" && stream["disposition"]["attached_pic"].as_i64() != Some(1)
    })?;
    let audio = streams
        .iter()
        .find(|stream| stream["codec_type"] == "audio");
    let (mut width, mut height) = (
        video["width"].as_u64()? as u32,
        video["height"].as_u64()? as u32,
    );
    // Rotation (balise `rotate` ou donnée « display matrix ») : l'image décodée
    // par ffmpeg est déjà redressée, ses dimensions sont donc échangées.
    let rotation = video["tags"]["rotate"]
        .as_str()
        .and_then(|value| value.parse::<i64>().ok())
        .or_else(|| {
            video["side_data_list"]
                .as_array()?
                .iter()
                .find_map(|data| data["rotation"].as_i64())
        })
        .unwrap_or(0);
    if rotation.rem_euclid(180) == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = video["avg_frame_rate"]
        .as_str()
        .and_then(parse_fraction)
        .or_else(|| video["r_frame_rate"].as_str().and_then(parse_fraction))
        .unwrap_or(25.0);
    let seconds = [&video["duration"], &json["format"]["duration"]]
        .iter()
        .find_map(|value| value.as_str().and_then(|text| text.parse::<f64>().ok()))
        .unwrap_or(0.0);
    Some(VideoInfo {
        duration: Duration::from_secs_f64(seconds.max(0.0)),
        width,
        height,
        fps: fps.clamp(1.0, 120.0),
        has_audio: audio.is_some(),
        audio_channels: audio
            .and_then(|stream| stream["channels"].as_u64())
            .map_or(2, |channels| channels as u16),
    })
}

/// Repli sans ffprobe : analyse du texte de `ffmpeg -i` (erreur normale, sans sortie).
fn info_from_ffmpeg_text(text: &str) -> Option<VideoInfo> {
    let duration = text.lines().find_map(|line| {
        let after = line.split("Duration:").nth(1)?;
        let clock = after.trim().split(',').next()?;
        let mut parts = clock.split(':');
        let hours: f64 = parts.next()?.trim().parse().ok()?;
        let minutes: f64 = parts.next()?.trim().parse().ok()?;
        let seconds: f64 = parts.next()?.trim().parse().ok()?;
        Some(hours * 3600.0 + minutes * 60.0 + seconds)
    })?;
    let video_line = text
        .lines()
        .find(|line| line.contains("Video:") && !line.contains("attached pic"))?;
    // « 1920x1080 » : premier mot de la forme LxH avec L et H numériques.
    let (width, height) = video_line
        .split(|character: char| !(character.is_ascii_digit() || character == 'x'))
        .find_map(|word| {
            let (width, height) = word.split_once('x')?;
            let (width, height): (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
            (width >= 16 && height >= 16).then_some((width, height))
        })?;
    let fps = video_line
        .split(',')
        .find_map(|part| {
            let part = part.trim();
            part.strip_suffix(" fps")
                .or_else(|| part.strip_suffix(" tbr"))
                .and_then(|value| value.trim().parse::<f64>().ok())
        })
        .unwrap_or(25.0);
    let audio_line = text.lines().find(|line| line.contains("Audio:"));
    let audio_channels = audio_line.map_or(2, |line| {
        if line.contains("5.1") || line.contains("6 channels") {
            6
        } else if line.contains("mono") {
            1
        } else {
            2
        }
    });
    Some(VideoInfo {
        duration: Duration::from_secs_f64(duration),
        width,
        height,
        fps: fps.clamp(1.0, 120.0),
        has_audio: audio_line.is_some(),
        audio_channels,
    })
}

/// Lit les informations d'une vidéo (la dernière lecture est gardée en cache :
/// l'interface et le moteur audio demandent la même vidéo l'un après l'autre).
pub fn probe(tools: &FfmpegTools, path: &Path) -> io::Result<VideoInfo> {
    static LAST: OnceLock<Mutex<Option<(PathBuf, VideoInfo)>>> = OnceLock::new();
    let cache = LAST.get_or_init(Default::default);
    if let Ok(last) = cache.lock() {
        if let Some((cached_path, info)) = last.as_ref() {
            if cached_path == path {
                return Ok(info.clone());
            }
        }
    }
    let info = probe_uncached(tools, path)?;
    if let Ok(mut last) = cache.lock() {
        *last = Some((path.to_path_buf(), info.clone()));
    }
    Ok(info)
}

fn probe_uncached(tools: &FfmpegTools, path: &Path) -> io::Result<VideoInfo> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidData, message.to_owned());
    if let Some(ffprobe) = &tools.ffprobe {
        let output = tools
            .command(ffprobe)
            .args([
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_streams",
                "-show_format",
            ])
            .arg(path)
            .output()?;
        if let Some(info) = serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|json| info_from_ffprobe(&json))
        {
            return Ok(info);
        }
        return Err(invalid(
            "fichier vidéo illisible (aucune piste vidéo trouvée)",
        ));
    }
    let output = tools
        .command(&tools.ffmpeg)
        .args(["-hide_banner", "-i"])
        .arg(path)
        .output()?;
    info_from_ffmpeg_text(&String::from_utf8_lossy(&output.stderr))
        .ok_or_else(|| invalid("fichier vidéo illisible (aucune piste vidéo trouvée)"))
}

// ───────────────────────── Images ─────────────────────────

pub struct VideoFrame {
    /// Instant de l'image dans la vidéo.
    pub pts: Duration,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Taille de sortie : largeur limitée à `max_width`, dimensions paires.
pub fn output_size(info: &VideoInfo, max_width: u32) -> (usize, usize) {
    let width = info.width.min(max_width).max(2);
    let height = (u64::from(info.height) * u64::from(width) / u64::from(info.width.max(1))) as u32;
    (
        ((width + 1) & !1) as usize,
        ((height.max(2) + 1) & !1) as usize,
    )
}

/// Flux d'images décodées par ffmpeg à partir d'une position. Arrêter le flux
/// (le laisser tomber) arrête ffmpeg.
pub struct FrameStream {
    receiver: Receiver<VideoFrame>,
    child: Child,
    pub width: usize,
    pub height: usize,
    pub fps: f64,
}

impl FrameStream {
    pub fn start(
        tools: &FfmpegTools,
        path: &Path,
        start: Duration,
        info: &VideoInfo,
        max_width: u32,
    ) -> io::Result<Self> {
        let (width, height) = output_size(info, max_width);
        let filter = format!(
            "fps={fps},scale={width}:{height}:flags=bilinear,format=rgba",
            fps = info.fps
        );
        let mut child = tools
            .command(&tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-ss"])
            .arg(format!("{:.3}", start.as_secs_f64()))
            .arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
            .arg(filter)
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("sortie de ffmpeg indisponible"))?;
        let (sender, receiver) = mpsc::sync_channel(FRAME_QUEUE);
        let fps = info.fps;
        thread::Builder::new()
            .name("solarsound-video-frames".to_owned())
            .spawn(move || read_frames(&mut stdout, &sender, start, width, height, fps))?;
        Ok(Self {
            receiver,
            child,
            width,
            height,
            fps,
        })
    }

    pub fn try_recv(&self) -> Result<VideoFrame, TryRecvError> {
        self.receiver.try_recv()
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_frames(
    stdout: &mut ChildStdout,
    sender: &SyncSender<VideoFrame>,
    start: Duration,
    width: usize,
    height: usize,
    fps: f64,
) {
    let mut index = 0_u64;
    loop {
        let mut rgba = vec![0u8; width * height * 4];
        if stdout.read_exact(&mut rgba).is_err() {
            return; // fin de la vidéo (ou ffmpeg arrêté)
        }
        let frame = VideoFrame {
            pts: start + Duration::from_secs_f64(index as f64 / fps),
            width,
            height,
            rgba,
        };
        if sender.send(frame).is_err() {
            return; // plus personne n'écoute : on s'arrête
        }
        index += 1;
    }
}

// ───────────────────────── Son ─────────────────────────

/// Vitesse de lecture appliquée au son quand le moteur ouvre une vidéo (1.0 =
/// normale). Variable globale car le moteur audio ouvre ses fichiers tout seul ;
/// l'interface la règle avant de lancer la lecture.
static AUDIO_SPEED_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000); // 1.0f32

pub fn set_audio_speed(speed: f32) {
    AUDIO_SPEED_BITS.store(speed.clamp(0.25, 10.0).to_bits(), Ordering::Relaxed);
}

pub fn audio_speed() -> f32 {
    f32::from_bits(AUDIO_SPEED_BITS.load(Ordering::Relaxed))
}

/// Son d'une vidéo, vu comme un fichier WAV lu en continu (sans seek : on
/// relance ffmpeg ailleurs pour se déplacer).
pub struct FfmpegAudio {
    child: Child,
    stdout: Mutex<ChildStdout>,
    pub channels: u16,
}

/// Filtre de changement de vitesse sans changer la hauteur : `atempo` n'accepte
/// que 0,5 à 2 par étage (selon la version de ffmpeg), on en enchaîne donc
/// plusieurs pour 0,25× ou 10×.
fn atempo_filter(speed: f32) -> String {
    let mut remaining = f64::from(speed.clamp(0.25, 10.0));
    let mut stages = Vec::new();
    while remaining > 2.0 + 1e-6 {
        stages.push(2.0);
        remaining /= 2.0;
    }
    while remaining < 0.5 - 1e-6 {
        stages.push(0.5);
        remaining /= 0.5;
    }
    stages.push(remaining);
    stages
        .iter()
        .map(|stage| format!("atempo={stage:.4}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Commande ffmpeg du son : piste audio, ou silence si la vidéo n'en a pas.
fn audio_arguments(
    path: &Path,
    start: Duration,
    info: &VideoInfo,
    speed: f32,
) -> (Vec<std::ffi::OsString>, u16) {
    let channels: u16 = if info.has_audio && info.audio_channels == 6 {
        6
    } else {
        2
    };
    let mut args: Vec<std::ffi::OsString> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
    ];
    if info.has_audio {
        args.extend([
            "-ss".into(),
            format!("{:.3}", start.as_secs_f64()).into(),
            "-i".into(),
            path.as_os_str().to_owned(),
        ]);
        args.extend([
            "-map".into(),
            "0:a:0".into(),
            "-vn".into(),
            "-sn".into(),
            "-dn".into(),
        ]);
        if (speed - 1.0).abs() > 0.001 {
            args.extend(["-af".into(), atempo_filter(speed).into()]);
        }
    } else {
        // Vidéo sans son : du silence de la durée restante, pour garder
        // l'horloge du lecteur audio.
        let remaining = info.duration.saturating_sub(start).as_secs_f64() / f64::from(speed);
        args.extend([
            "-f".into(),
            "lavfi".into(),
            "-i".into(),
            format!("anullsrc=r={AUDIO_SAMPLE_RATE}:cl=stereo").into(),
            "-t".into(),
            format!("{:.3}", remaining.max(0.1)).into(),
        ]);
    }
    args.extend([
        "-ac".into(),
        channels.to_string().into(),
        "-ar".into(),
        AUDIO_SAMPLE_RATE.to_string().into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        "-f".into(),
        "wav".into(),
        "pipe:1".into(),
    ]);
    (args, channels)
}

/// Ouvre le son de `path` à partir de `start`, à la vitesse `speed`.
pub fn open_audio(path: &Path, start: Duration, speed: f32) -> io::Result<FfmpegAudio> {
    let tools = FfmpegTools::locate()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, FFMPEG_MISSING_MESSAGE))?;
    let info = probe(&tools, path)?;
    let (args, channels) = audio_arguments(path, start, &info, speed);
    let mut child = tools
        .command(&tools.ffmpeg)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("sortie de ffmpeg indisponible"))?;
    Ok(FfmpegAudio {
        child,
        stdout: Mutex::new(stdout),
        channels,
    })
}

impl Read for FfmpegAudio {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stdout
            .get_mut()
            .map_err(|_| io::Error::other("flux audio empoisonné"))?
            .read(buffer)
    }
}

impl Seek for FfmpegAudio {
    fn seek(&mut self, _target: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "le son d'une vidéo se lit en continu",
        ))
    }
}

impl MediaSource for FfmpegAudio {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

impl Drop for FfmpegAudio {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ffmpeg_available() -> Option<FfmpegTools> {
        let tools = FfmpegTools::locate();
        if tools.is_none() {
            eprintln!("ffmpeg absent : test ignoré");
        }
        tools
    }

    fn make_clip(name: &str, with_audio: bool) -> Option<(FfmpegTools, PathBuf)> {
        let tools = ffmpeg_available()?;
        let path = std::env::temp_dir().join(format!("solarsound-{}-{name}", std::process::id()));
        let mut command = Command::new(&tools.ffmpeg);
        command.args([
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=25:duration=2",
        ]);
        if with_audio {
            command.args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=2",
                "-c:a",
                "aac",
            ]);
        }
        let status = command
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-shortest"])
            .arg(&path)
            .status()
            .ok()?;
        status.success().then_some((tools, path))
    }

    #[test]
    fn recognizes_video_extensions() {
        assert!(is_video_path(Path::new("a/film.MKV")));
        assert!(is_video_path(Path::new("clip.mp4")));
        assert!(!is_video_path(Path::new("musique.mp3")));
        assert!(!is_video_path(Path::new("sans_extension")));
    }

    #[test]
    fn reads_info_from_ffprobe_json_including_rotation() {
        let json: Value = serde_json::from_str(
            r#"{"streams":[
                {"codec_type":"video","disposition":{"attached_pic":1},"width":500,"height":500},
                {"codec_type":"video","width":1920,"height":1080,"avg_frame_rate":"30000/1001",
                 "tags":{"rotate":"90"},"disposition":{"attached_pic":0}},
                {"codec_type":"audio","channels":6}],
               "format":{"duration":"125.5"}}"#,
        )
        .unwrap();
        let info = info_from_ffprobe(&json).expect("info");
        assert_eq!((info.width, info.height), (1080, 1920));
        assert!((info.fps - 29.97).abs() < 0.01);
        assert_eq!(info.duration, Duration::from_secs_f64(125.5));
        assert!(info.has_audio);
        assert_eq!(info.audio_channels, 6);
        // Image de pochette seule (MP3) : pas une vidéo.
        let cover: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"video","disposition":{"attached_pic":1},"width":5,"height":5}]}"#,
        )
        .unwrap();
        assert!(info_from_ffprobe(&cover).is_none());
    }

    #[test]
    fn reads_info_from_ffmpeg_text_without_ffprobe() {
        let text = "Input #0, mov,mp4, from 'a.mp4':\n  Duration: 01:02:03.50, start: 0.000000, bitrate: 900 kb/s\n  \
            Stream #0:0(und): Video: h264 (High), yuv420p, 1280x720 [SAR 1:1 DAR 16:9], 24 fps, 24 tbr\n  \
            Stream #0:1(und): Audio: aac, 48000 Hz, 5.1, fltp";
        let info = info_from_ffmpeg_text(text).expect("info");
        assert_eq!((info.width, info.height), (1280, 720));
        assert_eq!(info.duration, Duration::from_secs_f64(3723.5));
        assert_eq!(info.fps, 24.0);
        assert!(info.has_audio && info.audio_channels == 6);
        assert!(info_from_ffmpeg_text("rien d'utile").is_none());
    }

    #[test]
    fn atempo_is_chained_to_stay_within_each_stage_limits() {
        assert_eq!(atempo_filter(1.5), "atempo=1.5000");
        assert_eq!(atempo_filter(0.5), "atempo=0.5000");
        assert_eq!(atempo_filter(4.0), "atempo=2.0000,atempo=2.0000");
        assert_eq!(atempo_filter(3.0), "atempo=2.0000,atempo=1.5000");
        assert_eq!(atempo_filter(0.25), "atempo=0.5000,atempo=0.5000");
        // Le produit des étages redonne la vitesse demandée.
        let product: f64 = atempo_filter(10.0)
            .split(',')
            .map(|stage| stage.trim_start_matches("atempo=").parse::<f64>().unwrap())
            .product();
        assert!((product - 10.0).abs() < 0.001);
    }

    #[test]
    fn output_size_is_even_and_capped() {
        let info = VideoInfo {
            duration: Duration::from_secs(1),
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
            audio_channels: 2,
        };
        assert_eq!(output_size(&info, 1280), (1280, 720));
        assert_eq!(output_size(&info, 4000), (1920, 1080));
        let odd = VideoInfo {
            width: 101,
            height: 57,
            ..info
        };
        let (width, height) = output_size(&odd, 1280);
        assert!(width % 2 == 0 && height % 2 == 0);
    }

    #[test]
    fn audio_command_covers_speed_surround_and_silent_videos() {
        let info = VideoInfo {
            duration: Duration::from_secs(10),
            width: 320,
            height: 180,
            fps: 25.0,
            has_audio: true,
            audio_channels: 6,
        };
        let text = |args: &[std::ffi::OsString]| {
            args.iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let (args, channels) =
            audio_arguments(Path::new("a.mp4"), Duration::from_secs(3), &info, 1.5);
        let command = text(&args);
        assert_eq!(channels, 6);
        assert!(
            command.contains("-ss 3.000")
                && command.contains("atempo=1.500")
                && command.contains("-ac 6")
        );
        let silent = VideoInfo {
            has_audio: false,
            ..info
        };
        let (args, channels) =
            audio_arguments(Path::new("a.avi"), Duration::from_secs(4), &silent, 2.0);
        let command = text(&args);
        assert_eq!(channels, 2);
        assert!(command.contains("anullsrc") && command.contains("-t 3.000"));
    }

    #[test]
    fn decodes_frames_with_increasing_timestamps_from_a_start_position() {
        let Some((tools, path)) = make_clip("frames.mp4", true) else {
            return;
        };
        let info = probe(&tools, &path).expect("probe");
        assert_eq!((info.width, info.height), (160, 90));
        assert!(info.has_audio && (info.duration.as_secs_f64() - 2.0).abs() < 0.2);
        let stream =
            FrameStream::start(&tools, &path, Duration::from_secs(1), &info, 1280).expect("flux");
        let mut frames = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while frames.len() < 10 && std::time::Instant::now() < deadline {
            match stream.try_recv() {
                Ok(frame) => frames.push(frame),
                Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(10)),
                Err(TryRecvError::Disconnected) => break,
            }
        }
        let _ = std::fs::remove_file(&path);
        assert!(frames.len() >= 10, "{} images seulement", frames.len());
        assert_eq!((frames[0].width, frames[0].height), (160, 90));
        assert_eq!(frames[0].rgba.len(), 160 * 90 * 4);
        assert!((frames[0].pts.as_secs_f64() - 1.0).abs() < 0.001);
        assert!(frames.windows(2).all(|pair| pair[1].pts > pair[0].pts));
        // L'image n'est pas vide (mire de test colorée).
        assert!(frames[0].rgba.iter().any(|&byte| byte != 0));
    }

    #[test]
    fn video_without_audio_gets_silence_and_is_probed() {
        let Some((tools, path)) = make_clip("silent.mp4", false) else {
            return;
        };
        let info = probe(&tools, &path).expect("probe");
        assert!(!info.has_audio);
        let mut audio = open_audio(&path, Duration::ZERO, 1.0).expect("silence");
        let mut header = [0u8; 4];
        audio.read_exact(&mut header).expect("lecture");
        let _ = std::fs::remove_file(&path);
        assert_eq!(&header, b"RIFF");
    }
}

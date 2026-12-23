use std::error::Error;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::cd;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rtrb::{Consumer, Producer, RingBuffer};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

pub type AudioResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const AUDIO_BUFFER_FRAMES: usize = 16_384;
const MAX_MASTER_VOLUME: f32 = 1.25;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum SurroundChannel {
    FrontLeft = 0,
    FrontRight = 1,
    Center = 2,
    Lfe = 3,
    SurroundLeft = 4,
    SurroundRight = 5,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpatialConfig {
    pub gain_fl: f32,
    pub gain_fr: f32,
    pub gain_c: f32,
    pub gain_lfe: f32,
    pub gain_sl: f32,
    pub gain_sr: f32,
    pub double_front_to_surround: bool,
    pub surround_blend: f32,
    pub phase_to_surround: bool,
    pub phase_rear_blend: f32,
    pub mix_to_lfe: bool,
    pub lfe_low_pass_hz: f32,
    pub lfe_gain: f32,
    pub master_volume: f32,
    pub stereo_separation: f32,
    pub mix_mono: bool,
    pub invert_stereo: bool,
    pub rotation_enabled: bool,
    pub rotation_speed: f32,
    pub rotation_spread: f32,
}

impl Default for SpatialConfig {
    fn default() -> Self {
        Self {
            gain_fl: 1.0,
            gain_fr: 1.0,
            gain_c: 0.0,
            gain_lfe: 0.8,
            gain_sl: 0.8,
            gain_sr: 0.8,
            double_front_to_surround: true,
            surround_blend: 0.6,
            phase_to_surround: false,
            phase_rear_blend: 0.8,
            mix_to_lfe: true,
            lfe_low_pass_hz: 80.0,
            lfe_gain: 1.0,
            master_volume: 1.0,
            stereo_separation: 1.0,
            mix_mono: false,
            invert_stereo: false,
            rotation_enabled: false,
            rotation_speed: 0.1,
            rotation_spread: 0.5,
        }
    }
}

impl SpatialConfig {
    /// Lit la configuration enregistrée dans la session (mêmes clés que la
    /// version Python). Une clé absente garde sa valeur par défaut, une valeur
    /// hors limites est ramenée dans les limites acceptées par le moteur.
    pub fn from_session_json(value: &serde_json::Value) -> Self {
        let default = Self::default();
        let float = |key: &str, fallback: f32, min: f32, max: f32| {
            value
                .get(key)
                .and_then(serde_json::Value::as_f64)
                .map_or(fallback, |number| (number as f32).clamp(min, max))
        };
        let flag = |key: &str, fallback: bool| {
            value
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(fallback)
        };
        Self {
            gain_fl: float("gain_fl", default.gain_fl, 0.0, 2.0),
            gain_fr: float("gain_fr", default.gain_fr, 0.0, 2.0),
            gain_c: float("gain_c", default.gain_c, 0.0, 2.0),
            gain_lfe: float("gain_lfe", default.gain_lfe, 0.0, 2.0),
            gain_sl: float("gain_sl", default.gain_sl, 0.0, 2.0),
            gain_sr: float("gain_sr", default.gain_sr, 0.0, 2.0),
            double_front_to_surround: flag(
                "double_front_to_surround",
                default.double_front_to_surround,
            ),
            surround_blend: float("surround_blend", default.surround_blend, 0.0, 1.0),
            phase_to_surround: flag("phase_to_surround", default.phase_to_surround),
            phase_rear_blend: float("phase_rear_blend", default.phase_rear_blend, 0.0, 1.0),
            mix_to_lfe: flag("mix_to_lfe", default.mix_to_lfe),
            lfe_low_pass_hz: float("lfe_low_pass_hz", default.lfe_low_pass_hz, 20.0, 500.0),
            lfe_gain: float("lfe_gain", default.lfe_gain, 0.0, 2.0),
            master_volume: float("master_volume", default.master_volume, 0.0, 2.0),
            stereo_separation: float("stereo_separation", default.stereo_separation, 0.0, 1.0),
            mix_mono: flag("mix_mono", default.mix_mono),
            invert_stereo: flag("invert_stereo", default.invert_stereo),
            rotation_enabled: flag("rotation_enabled", default.rotation_enabled),
            rotation_speed: float("rotation_speed", default.rotation_speed, 0.0, 10.0),
            rotation_spread: float("rotation_spread", default.rotation_spread, 0.0, 1.0),
        }
    }

    /// Format de la session (mêmes clés que la version Python).
    pub fn to_session_json(&self) -> serde_json::Value {
        serde_json::json!({
            "gain_fl": self.gain_fl,
            "gain_fr": self.gain_fr,
            "gain_c": self.gain_c,
            "gain_lfe": self.gain_lfe,
            "gain_sl": self.gain_sl,
            "gain_sr": self.gain_sr,
            "double_front_to_surround": self.double_front_to_surround,
            "surround_blend": self.surround_blend,
            "phase_to_surround": self.phase_to_surround,
            "phase_rear_blend": self.phase_rear_blend,
            "mix_to_lfe": self.mix_to_lfe,
            "lfe_low_pass_hz": self.lfe_low_pass_hz,
            "lfe_gain": self.lfe_gain,
            "master_volume": self.master_volume,
            "rotation_enabled": self.rotation_enabled,
            "rotation_speed": self.rotation_speed,
            "rotation_spread": self.rotation_spread,
            "stereo_separation": self.stereo_separation,
            "mix_mono": self.mix_mono,
            "invert_stereo": self.invert_stereo,
        })
    }

    fn validate(&self) -> io::Result<()> {
        let gains = [
            self.gain_fl,
            self.gain_fr,
            self.gain_c,
            self.gain_lfe,
            self.gain_sl,
            self.gain_sr,
            self.lfe_gain,
        ];
        if gains
            .iter()
            .any(|gain| !gain.is_finite() || !(0.0..=2.0).contains(gain))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "les gains spatiaux doivent être compris entre 0 et 2",
            ));
        }
        let blends = [
            self.surround_blend,
            self.phase_rear_blend,
            self.stereo_separation,
        ];
        if blends
            .iter()
            .any(|blend| !blend.is_finite() || !(0.0..=1.0).contains(blend))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "les paramètres de mixage stéréo doivent être compris entre 0 et 1",
            ));
        }
        if !self.lfe_low_pass_hz.is_finite() || self.lfe_low_pass_hz <= 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "la fréquence de coupure LFE doit être positive",
            ));
        }
        if !self.master_volume.is_finite() || !(0.0..=2.0).contains(&self.master_volume) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "le volume principal doit être compris entre 0 et 2",
            ));
        }
        if !self.rotation_speed.is_finite() || !(0.01..=2.0).contains(&self.rotation_speed) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "la vitesse de rotation doit être comprise entre 0,01 et 2 tours par seconde",
            ));
        }
        if !self.rotation_spread.is_finite() || !(0.0..=1.0).contains(&self.rotation_spread) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "l’étalement de rotation doit être compris entre 0 et 1",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum EqualizerMode {
    #[default]
    Bands,
    Free,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EqualizerConfig {
    pub enabled: bool,
    pub frequencies: Vec<f32>,
    pub gains: Vec<f32>,
    pub free_frequencies: Vec<f32>,
    pub free_gains: Vec<f32>,
    pub mode: EqualizerMode,
}

impl Default for EqualizerConfig {
    fn default() -> Self {
        let frequencies = vec![20.0, 80.0, 200.0, 500.0, 1250.0, 3000.0, 7500.0, 16000.0];
        let gains = vec![0.0; frequencies.len()];
        Self {
            enabled: true,
            free_frequencies: frequencies.clone(),
            free_gains: gains.clone(),
            frequencies,
            gains,
            mode: EqualizerMode::Bands,
        }
    }
}

impl EqualizerConfig {
    fn validate(&self) -> io::Result<()> {
        if self.frequencies.len() != self.gains.len()
            || self.free_frequencies.len() != self.free_gains.len()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "chaque fréquence d’égaliseur doit avoir un gain associé",
            ));
        }
        if self.frequencies.len() > 32 || self.free_frequencies.len() > 32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "l’égaliseur accepte au maximum 32 bandes",
            ));
        }
        if self
            .frequencies
            .iter()
            .chain(&self.free_frequencies)
            .any(|frequency| !frequency.is_finite() || !(20.0..=20_000.0).contains(frequency))
            || self
                .gains
                .iter()
                .chain(&self.free_gains)
                .any(|gain| !gain.is_finite() || !(-12.0..=12.0).contains(gain))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "les fréquences doivent être entre 20 et 20 000 Hz et les gains entre -12 et 12 dB",
            ));
        }
        Ok(())
    }

    fn active_bands(&self) -> (&[f32], &[f32]) {
        match self.mode {
            EqualizerMode::Bands => (&self.frequencies, &self.gains),
            EqualizerMode::Free => (&self.free_frequencies, &self.free_gains),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PeakingBand {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    state: [[f64; 2]; 2],
}

struct EqualizerProcessor {
    sample_rate: f64,
    signature: Vec<(f32, f32)>,
    bands: Vec<PeakingBand>,
    headroom_gain: f64,
    enabled: bool,
}

impl EqualizerProcessor {
    fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: f64::from(sample_rate),
            signature: Vec::new(),
            bands: Vec::new(),
            headroom_gain: 1.0,
            enabled: false,
        }
    }

    fn update_config(&mut self, config: &EqualizerConfig) {
        self.enabled = config.enabled;
        if !self.enabled {
            return;
        }
        let (frequencies, gains) = config.active_bands();
        let signature: Vec<_> = frequencies
            .iter()
            .copied()
            .zip(gains.iter().copied())
            .collect();
        if signature == self.signature {
            return;
        }

        let reset_state = self.bands.len() != signature.len();
        let mut bands = Vec::with_capacity(signature.len());
        for (index, (frequency, gain)) in signature.iter().copied().enumerate() {
            let frequency = f64::from(frequency).max(20.0).min(self.sample_rate * 0.45);
            let gain = f64::from(gain);
            let amplitude = 10.0_f64.powf(gain / 40.0);
            let omega = 2.0 * std::f64::consts::PI * frequency / self.sample_rate;
            let alpha = omega.sin() / 2.0;
            let cosine = omega.cos();
            let a0 = 1.0 + alpha / amplitude;
            let state = if reset_state {
                [[0.0; 2]; 2]
            } else {
                self.bands[index].state
            };
            bands.push(PeakingBand {
                b0: (1.0 + alpha * amplitude) / a0,
                b1: (-2.0 * cosine) / a0,
                b2: (1.0 - alpha * amplitude) / a0,
                a1: (-2.0 * cosine) / a0,
                a2: (1.0 - alpha / amplitude) / a0,
                state,
            });
        }
        self.headroom_gain = headroom_gain(&bands);
        self.signature = signature;
        self.bands = bands;
    }

    fn process_frame(&mut self, input: [f32; 2]) -> [f32; 2] {
        if !self.enabled || self.bands.is_empty() {
            return input;
        }
        let mut output = [f64::from(input[0]), f64::from(input[1])];
        for band in &mut self.bands {
            for (channel, sample) in output.iter_mut().enumerate() {
                let state = &mut band.state[channel];
                let value = band.b0 * *sample + state[0];
                state[0] = band.b1 * *sample - band.a1 * value + state[1];
                state[1] = band.b2 * *sample - band.a2 * value;
                *sample = value;
            }
        }
        [
            (output[0] * self.headroom_gain) as f32,
            (output[1] * self.headroom_gain) as f32,
        ]
    }
}

fn headroom_gain(bands: &[PeakingBand]) -> f64 {
    let mut maximum = 0.0_f64;
    for point in 0..4096 {
        let omega = std::f64::consts::PI * point as f64 / 4096.0;
        let cosine = omega.cos();
        let sine = omega.sin();
        let cosine2 = (2.0 * omega).cos();
        let sine2 = (2.0 * omega).sin();
        let mut response = 1.0;
        for band in bands {
            let numerator_real = band.b0 + band.b1 * cosine + band.b2 * cosine2;
            let numerator_imaginary = -band.b1 * sine - band.b2 * sine2;
            let denominator_real = 1.0 + band.a1 * cosine + band.a2 * cosine2;
            let denominator_imaginary = -band.a1 * sine - band.a2 * sine2;
            let numerator = numerator_real.powi(2) + numerator_imaginary.powi(2);
            let denominator = denominator_real.powi(2) + denominator_imaginary.powi(2);
            response *= (numerator / denominator).sqrt();
        }
        maximum = maximum.max(response);
    }
    if maximum > 1.000001 {
        10.0_f64.powf(-1.0 / 20.0) / maximum
    } else {
        1.0
    }
}

struct SpatialProcessor {
    sample_rate: f32,
    cutoff_hz: f32,
    alpha: f32,
    previous_lfe: f32,
    rotation_angle: f64,
}

impl SpatialProcessor {
    fn new(sample_rate: u32) -> Self {
        let mut processor = Self {
            sample_rate: sample_rate as f32,
            cutoff_hz: 0.0,
            alpha: 0.0,
            previous_lfe: 0.0,
            rotation_angle: 0.0,
        };
        processor.set_cutoff(80.0);
        processor
    }

    fn set_cutoff(&mut self, cutoff_hz: f32) {
        if (self.cutoff_hz - cutoff_hz).abs() < f32::EPSILON {
            return;
        }
        let upper_limit = (self.sample_rate * 0.45).max(1.0);
        let cutoff_hz = cutoff_hz.clamp(1.0, upper_limit);
        let rc = 1.0 / (2.0 * std::f32::consts::PI * cutoff_hz);
        let dt = 1.0 / self.sample_rate.max(1.0);
        self.alpha = dt / (rc + dt);
        self.cutoff_hz = cutoff_hz;
    }

    fn process(&mut self, input: &[f32], config: &SpatialConfig) -> [f32; 6] {
        let mut output = [0.0; 6];
        if input.len() == 6 {
            for (output_sample, sample) in output.iter_mut().zip(input) {
                *output_sample = sample * config.master_volume;
            }
            return output.map(|sample| sample.clamp(-1.0, 1.0));
        }

        let (mut left, mut right) = match input {
            [mono] => (*mono, *mono),
            [left, right] => (*left, *right),
            _ => return output,
        };
        if config.invert_stereo {
            std::mem::swap(&mut left, &mut right);
        }
        if config.mix_mono {
            let mono = (left + right) * 0.5;
            left = mono;
            right = mono;
        } else if config.stereo_separation < 0.9999 {
            let mid = (left + right) * 0.5;
            let side = (left - right) * 0.5;
            left = mid + config.stereo_separation * side;
            right = mid - config.stereo_separation * side;
        }

        if config.rotation_enabled {
            const SPEAKER_CHANNELS: [usize; 4] = [
                SurroundChannel::FrontLeft as usize,
                SurroundChannel::FrontRight as usize,
                SurroundChannel::SurroundRight as usize,
                SurroundChannel::SurroundLeft as usize,
            ];
            let spread = f64::from(config.rotation_spread);
            let exponent = 16.0 * (1.0 - spread) + spread;
            let half_angle = self.rotation_angle / 2.0;
            let (sine, cosine) = half_angle.sin_cos();
            let inverse_sqrt_two = std::f64::consts::FRAC_1_SQRT_2;
            let gains = [
                cosine.abs().powf(exponent),
                ((cosine + sine) * inverse_sqrt_two).abs().powf(exponent),
                sine.abs().powf(exponent),
                ((sine - cosine) * inverse_sqrt_two).abs().powf(exponent),
            ];
            for (index, channel) in SPEAKER_CHANNELS.into_iter().enumerate() {
                let gain_left = gains[index] as f32;
                let opposite_index = (index + 2) % gains.len();
                let gain_right = gains[opposite_index] as f32;
                output[channel] = left * gain_left + right * gain_right;
            }
            let delta_angle = std::f64::consts::TAU * f64::from(config.rotation_speed)
                / f64::from(self.sample_rate.max(1.0));
            self.rotation_angle =
                (self.rotation_angle + delta_angle).rem_euclid(std::f64::consts::TAU);
        } else if config.phase_to_surround {
            let mid = (left + right) * 0.5;
            let side = (left - right) * 0.5;
            let rear = config.phase_rear_blend;
            let front_side = 1.0 - rear;
            output[SurroundChannel::FrontLeft as usize] =
                (mid + front_side * side) * config.gain_fl;
            output[SurroundChannel::FrontRight as usize] =
                (mid - front_side * side) * config.gain_fr;
            output[SurroundChannel::SurroundLeft as usize] = side * rear * config.gain_sl;
            output[SurroundChannel::SurroundRight as usize] = -side * rear * config.gain_sr;
        } else {
            output[SurroundChannel::FrontLeft as usize] = left * config.gain_fl;
            output[SurroundChannel::FrontRight as usize] = right * config.gain_fr;
            if config.double_front_to_surround {
                output[SurroundChannel::SurroundLeft as usize] =
                    left * config.surround_blend * config.gain_sl;
                output[SurroundChannel::SurroundRight as usize] =
                    right * config.surround_blend * config.gain_sr;
            }
        }

        let mid = (left + right) * 0.5;
        if config.gain_c > 0.0 {
            output[SurroundChannel::Center as usize] = mid * config.gain_c;
        }
        if config.mix_to_lfe {
            self.set_cutoff(config.lfe_low_pass_hz);
            self.previous_lfe += self.alpha * (mid - self.previous_lfe);
            output[SurroundChannel::Lfe as usize] =
                self.previous_lfe * config.gain_lfe * config.lfe_gain;
        }

        output.map(|sample| (sample * config.master_volume).clamp(-1.0, 1.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg(test)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

#[cfg(test)]
impl DecodedAudio {
    pub fn frame_count(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / usize::from(self.channels)
        }
    }

    pub fn duration(&self) -> Duration {
        if self.sample_rate == 0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(self.frame_count() as f64 / f64::from(self.sample_rate))
        }
    }
}

struct PlaybackState {
    paused: AtomicBool,
    ended: AtomicBool,
    decoder_finished: AtomicBool,
    volume_bits: AtomicU32,
    frame_position: AtomicUsize,
}

impl PlaybackState {
    fn new(initial_frame: usize, paused: bool) -> Self {
        Self {
            paused: AtomicBool::new(paused),
            ended: AtomicBool::new(false),
            decoder_finished: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            frame_position: AtomicUsize::new(initial_frame),
        }
    }
}

/// Copie légère de ce que le moteur joue, pour l'animation solaire.
///
/// Le callback audio est « temps réel » : il ne doit jamais attendre un verrou.
/// On y écrit donc dans un anneau d'échantillons atomiques (un seul écrivain :
/// le callback ; un lecteur : l'interface). Si le lecteur lit pendant une
/// écriture, il peut voir un échantillon de 20 ms de trop ou de moins — sans
/// conséquence pour un affichage, et sans aucun verrou côté audio.
pub struct VisualTap {
    samples: Box<[AtomicU32]>,
    /// Nombre total d'échantillons écrits depuis le dernier `reset`.
    written: AtomicUsize,
    sample_rate: AtomicU32,
}

impl VisualTap {
    /// Puissance de 2 (≥ taille de la FFT) : l'indice se calcule avec un masque.
    const CAPACITY: usize = 8192;

    pub fn new() -> Self {
        Self {
            samples: (0..Self::CAPACITY).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            sample_rate: AtomicU32::new(0),
        }
    }

    /// Appelé depuis le callback audio, une fois par image jouée.
    fn push(&self, sample: f32) {
        let index = self.written.load(Ordering::Relaxed);
        self.samples[index & (Self::CAPACITY - 1)].store(sample.to_bits(), Ordering::Relaxed);
        self.written.store(index.wrapping_add(1), Ordering::Release);
    }

    fn reset(&self, sample_rate: u32) {
        self.sample_rate.store(sample_rate, Ordering::Relaxed);
        self.written.store(0, Ordering::Release);
    }

    /// Recopie les `out.len()` derniers échantillons (du plus ancien au plus
    /// récent) et rend la fréquence d'échantillonnage ; `None` s'il n'y en a
    /// pas encore assez (début de lecture, arrêt).
    pub fn latest(&self, out: &mut [f32]) -> Option<u32> {
        let written = self.written.load(Ordering::Acquire);
        if written < out.len() {
            return None;
        }
        let first = written - out.len();
        for (offset, slot) in out.iter_mut().enumerate() {
            let bits =
                self.samples[(first + offset) & (Self::CAPACITY - 1)].load(Ordering::Relaxed);
            *slot = f32::from_bits(bits);
        }
        Some(self.sample_rate.load(Ordering::Relaxed))
    }
}

impl Default for VisualTap {
    fn default() -> Self {
        Self::new()
    }
}

pub struct AudioEngine {
    stream: Option<cpal::Stream>,
    playback: Option<Arc<PlaybackState>>,
    sample_rate: Option<u32>,
    duration: Option<Duration>,
    current_path: Option<std::path::PathBuf>,
    errors: Option<Receiver<String>>,
    stop_decoder: Option<Arc<AtomicBool>>,
    decoder_thread: Option<JoinHandle<()>>,
    spatial_config: Arc<RwLock<SpatialConfig>>,
    equalizer_config: Arc<RwLock<EqualizerConfig>>,
    visual_tap: Arc<VisualTap>,
}

fn position_to_output_frame(position: Duration, sample_rate: u32) -> usize {
    (position.as_secs_f64() * f64::from(sample_rate)).floor() as usize
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self::with_visual_tap(Arc::new(VisualTap::new()))
    }

    /// Le propriétaire du moteur garde un `Arc` sur le même tampon pour le lire.
    pub fn with_visual_tap(visual_tap: Arc<VisualTap>) -> Self {
        Self {
            stream: None,
            playback: None,
            sample_rate: None,
            duration: None,
            current_path: None,
            errors: None,
            stop_decoder: None,
            decoder_thread: None,
            spatial_config: Arc::new(RwLock::new(SpatialConfig::default())),
            equalizer_config: Arc::new(RwLock::new(EqualizerConfig::default())),
            visual_tap,
        }
    }

    pub fn play_file(&mut self, path: &Path) -> AudioResult<()> {
        self.play_file_at(path, Duration::ZERO)
    }

    pub fn play_file_at(&mut self, path: &Path, position: Duration) -> AudioResult<()> {
        self.play_file_from(path, position, false)
    }

    fn play_file_from(
        &mut self,
        path: &Path,
        position: Duration,
        initially_paused: bool,
    ) -> AudioResult<()> {
        let mut decoder = prepare_audio_file_at(path, position)?;
        if !matches!(decoder.channels, 1 | 2 | 6) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "le moteur audio prend actuellement en charge les fichiers mono, stéréo ou 5.1, pas {} canaux",
                    decoder.channels
                ),
            )
            .into());
        }

        let position = decoder.duration.map_or(position, |duration| {
            position.min(duration.saturating_sub(Duration::from_nanos(1)))
        });
        if !position.is_zero() && !decoder.positioned {
            seek_prepared_decoder(&mut decoder, position)?;
        }
        let duration = decoder.duration;
        self.stop()?;

        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "aucun périphérique de sortie audio",
            )
        })?;
        // On essaie les configurations dans l'ordre et on garde la première que
        // le périphérique accepte réellement (Windows peut en annoncer qu'il
        // refuse ensuite d'ouvrir, avec l'erreur « Paramètre incorrect »).
        let mut opened = None;
        let mut last_error: Option<Box<dyn std::error::Error + Send + Sync>> = None;
        for (config, sample_format) in
            output_candidates(&device, decoder.channels, decoder.sample_rate)?
        {
            if config.channels == 0 {
                continue;
            }
            let (producer, consumer) = RingBuffer::new(AUDIO_BUFFER_FRAMES);
            let initial_frame = position_to_output_frame(position, config.sample_rate);
            let playback = Arc::new(PlaybackState::new(initial_frame, initially_paused));
            let (error_sender, error_receiver) = mpsc::channel();
            match build_stream_for_format(
                &device,
                &config,
                sample_format,
                consumer,
                Arc::clone(&playback),
                Arc::clone(&self.visual_tap),
                error_sender.clone(),
            ) {
                Ok(stream) => {
                    opened = Some((
                        config,
                        producer,
                        playback,
                        error_sender,
                        error_receiver,
                        stream,
                    ));
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let Some((config, producer, playback, error_sender, error_receiver, stream)) = opened
        else {
            return Err(last_error.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "le périphérique audio ne déclare aucun canal de sortie",
                )
                .into()
            }));
        };
        self.visual_tap.reset(config.sample_rate);
        let stop_decoder = Arc::new(AtomicBool::new(false));
        let worker_playback = Arc::clone(&playback);
        let worker_stop = Arc::clone(&stop_decoder);
        let worker_spatial_config = Arc::clone(&self.spatial_config);
        let worker_equalizer_config = Arc::clone(&self.equalizer_config);
        let worker = thread::Builder::new()
            .name("solarsound-audio-decoder".to_owned())
            .spawn(move || {
                if let Err(error) = decode_to_ring(
                    decoder,
                    config.sample_rate,
                    producer,
                    &worker_stop,
                    &worker_spatial_config,
                    &worker_equalizer_config,
                ) {
                    let _ = error_sender.send(error.to_string());
                }
                worker_playback
                    .decoder_finished
                    .store(true, Ordering::Release);
            })?;
        if let Err(error) = stream.play() {
            stop_decoder.store(true, Ordering::Release);
            drop(stream);
            if worker.join().is_err() {
                return Err(io::Error::other("le thread de décodage audio a échoué").into());
            }
            return Err(Box::new(error));
        }

        self.stream = Some(stream);
        self.playback = Some(playback);
        self.sample_rate = Some(config.sample_rate);
        self.duration = duration;
        self.current_path = Some(path.to_path_buf());
        self.errors = Some(error_receiver);
        self.stop_decoder = Some(stop_decoder);
        self.decoder_thread = Some(worker);
        Ok(())
    }

    pub fn seek(&mut self, position: Duration) -> AudioResult<()> {
        let path = self.current_path.clone().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "aucune piste active à déplacer")
        })?;
        let initially_paused = self
            .playback
            .as_ref()
            .is_some_and(|playback| playback.paused.load(Ordering::Relaxed));
        self.play_file_from(&path, position, initially_paused)
    }

    pub fn pause(&self) {
        if let Some(playback) = &self.playback {
            playback.paused.store(true, Ordering::Relaxed);
        }
    }

    pub fn resume(&self) {
        if let Some(playback) = &self.playback {
            if !playback.ended.load(Ordering::Relaxed) {
                playback.paused.store(false, Ordering::Relaxed);
            }
        }
    }

    pub fn stop(&mut self) -> AudioResult<()> {
        if let Some(stop_decoder) = self.stop_decoder.take() {
            stop_decoder.store(true, Ordering::Release);
        }
        self.stream = None;
        self.visual_tap.reset(0);
        let worker_failed = self
            .decoder_thread
            .take()
            .is_some_and(|worker| worker.join().is_err());
        self.playback = None;
        self.sample_rate = None;
        self.duration = None;
        self.current_path = None;
        self.errors = None;
        if worker_failed {
            Err(io::Error::other("le thread de décodage audio a échoué").into())
        } else {
            Ok(())
        }
    }

    pub fn set_volume(&self, volume: f32) {
        if let Some(playback) = &self.playback {
            let volume = if volume.is_finite() {
                volume.clamp(0.0, MAX_MASTER_VOLUME)
            } else {
                0.0
            };
            playback
                .volume_bits
                .store(volume.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn spatial_config(&self) -> AudioResult<SpatialConfig> {
        self.spatial_config
            .read()
            .map(|config| config.clone())
            .map_err(|_| io::Error::other("configuration spatiale empoisonnée").into())
    }

    pub fn set_spatial_config(&self, config: SpatialConfig) -> AudioResult<()> {
        config.validate()?;
        *self
            .spatial_config
            .write()
            .map_err(|_| io::Error::other("configuration spatiale empoisonnée"))? = config;
        Ok(())
    }

    pub fn equalizer_config(&self) -> AudioResult<EqualizerConfig> {
        self.equalizer_config
            .read()
            .map(|config| config.clone())
            .map_err(|_| io::Error::other("configuration de l’égaliseur empoisonnée").into())
    }

    pub fn set_equalizer_config(&self, config: EqualizerConfig) -> AudioResult<()> {
        config.validate()?;
        *self
            .equalizer_config
            .write()
            .map_err(|_| io::Error::other("configuration de l’égaliseur empoisonnée"))? = config;
        Ok(())
    }

    pub fn position(&self) -> Option<Duration> {
        let playback = self.playback.as_ref()?;
        let sample_rate = self.sample_rate?;
        Some(Duration::from_secs_f64(
            playback.frame_position.load(Ordering::Relaxed) as f64 / f64::from(sample_rate),
        ))
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn is_finished(&self) -> bool {
        self.playback
            .as_ref()
            .is_some_and(|playback| playback.ended.load(Ordering::Relaxed))
    }

    pub fn take_error(&self) -> Option<String> {
        self.errors.as_ref()?.try_recv().ok()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("erreur lors de l’arrêt du moteur audio : {error}");
        }
    }
}

/// Configurations de sortie à essayer, dans l'ordre de préférence.
///
/// - Fichier 5.1 : une sortie 6 canaux si le périphérique en propose une.
/// - Sinon la configuration **par défaut du périphérique** : c'est elle qui suit
///   le réglage de Windows (Paramètres > Son > Format). Avec des enceintes
///   réglées en 5.1 elle a 6 canaux, et le mixage 5.1 (surrounds, caisson)
///   joue alors aussi pour un fichier stéréo ; réglées en stéréo, le mixage est
///   replié sur deux canaux.
fn output_candidates(
    device: &cpal::Device,
    source_channels: u16,
    source_rate: u32,
) -> AudioResult<Vec<(cpal::StreamConfig, SampleFormat)>> {
    let mut candidates = Vec::new();
    if source_channels == 6 {
        if let Ok(mut supported_configs) = device.supported_output_configs() {
            if let Some(config_range) = supported_configs.find(|range| range.channels() == 6) {
                let rate = source_rate.clamp(
                    config_range.min_sample_rate(),
                    config_range.max_sample_rate(),
                );
                if let Some(config) = config_range.try_with_sample_rate(rate) {
                    let sample_format = config.sample_format();
                    candidates.push((config.into(), sample_format));
                }
            }
        }
    }
    let config = device.default_output_config()?;
    let sample_format = config.sample_format();
    candidates.push((config.into(), sample_format));
    Ok(candidates)
}

#[cfg(test)]
pub fn decode_audio_file(path: &Path) -> AudioResult<DecodedAudio> {
    decode_audio_all(prepare_audio_file(path)?)
}

fn prepare_audio_file(path: &Path) -> AudioResult<PreparedDecoder> {
    prepare_audio_file_at(path, Duration::ZERO)
}

/// Comme `prepare_audio_file`, mais pour une vidéo le son est décodé par ffmpeg
/// **à partir de `position`** (le flux n'est pas déplaçable) : le décodeur est
/// alors déjà positionné (`positioned`) et ne doit pas être déplacé de nouveau.
fn prepare_audio_file_at(path: &Path, position: Duration) -> AudioResult<PreparedDecoder> {
    if crate::video::is_video_path(path) {
        let audio = crate::video::open_audio(path, position, crate::video::audio_speed())?;
        let mut hint = Hint::new();
        hint.with_extension("wav");
        let mut prepared = prepare_audio_source(Box::new(audio), &hint)?;
        prepared.positioned = true;
        // La durée annoncée par l'en-tête du flux n'a pas de sens : l'interface
        // connaît celle de la vidéo.
        prepared.duration = None;
        return Ok(prepared);
    }
    if let Some((drive, track)) = cd::parse_cd_path(path) {
        // Piste de CD : exposée comme un fichier WAV (voir `cd.rs`).
        let mut hint = Hint::new();
        hint.with_extension("wav");
        return prepare_audio_source(Box::new(cd::open_cd_source(drive, track)?), &hint);
    }
    let file = Box::new(File::open(path)?);
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }
    prepare_audio_source(file, &hint)
}

#[cfg(test)]
fn decode_audio_source(source: Box<dyn MediaSource>, hint: &Hint) -> AudioResult<DecodedAudio> {
    decode_audio_all(prepare_audio_source(source, hint)?)
}

struct PreparedDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    duration: Option<Duration>,
    time_base: TimeBase,
    seek_target_ts: Option<u64>,
    /// Source déjà placée à la position demandée (son d'une vidéo).
    positioned: bool,
}

fn prepare_audio_source(source: Box<dyn MediaSource>, hint: &Hint) -> AudioResult<PreparedDecoder> {
    let media_source = MediaSourceStream::new(source, Default::default());
    let probed = symphonia::default::get_probe().format(
        hint,
        media_source,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    )?;
    let format = probed.format;
    let track = format.default_track().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "le fichier ne contient aucune piste audio",
        )
    })?;
    let track_id = track.id;
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "fréquence audio inconnue"))?;
    let channels = track
        .codec_params
        .channels
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "nombre de canaux inconnu"))?
        .count();
    let channels = u16::try_from(channels)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "nombre de canaux invalide"))?;
    if sample_rate == 0 || channels == 0 {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "paramètres audio invalides").into(),
        );
    }

    let decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let time_base = track
        .codec_params
        .time_base
        .unwrap_or_else(|| TimeBase::new(1, sample_rate));
    let duration = track
        .codec_params
        .n_frames
        .map(|frames| Duration::from_secs_f64(frames as f64 / f64::from(sample_rate)));
    Ok(PreparedDecoder {
        format,
        decoder,
        track_id,
        sample_rate,
        channels,
        duration,
        time_base,
        seek_target_ts: None,
        positioned: false,
    })
}

fn seek_prepared_decoder(prepared: &mut PreparedDecoder, position: Duration) -> AudioResult<()> {
    let seeked = prepared.format.seek(
        SeekMode::Accurate,
        SeekTo::Time {
            time: Time::from(position),
            track_id: Some(prepared.track_id),
        },
    )?;
    prepared.decoder.reset();
    prepared.seek_target_ts = Some(seeked.required_ts);
    Ok(())
}

#[cfg(test)]
fn decode_audio_all(mut prepared: PreparedDecoder) -> AudioResult<DecodedAudio> {
    let mut samples = Vec::new();
    loop {
        let packet = match prepared.format.next_packet() {
            Ok(packet) => packet,
            Err(DecodeError::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(error) => return Err(Box::new(error)),
        };
        if packet.track_id() != prepared.track_id {
            continue;
        }

        match prepared.decoder.decode(&packet) {
            Ok(audio_buffer) => {
                if audio_buffer.spec().rate != prepared.sample_rate
                    || audio_buffer.spec().channels.count() != usize::from(prepared.channels)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "les paramètres audio changent au milieu du fichier",
                    )
                    .into());
                }
                let mut sample_buffer =
                    SampleBuffer::<f32>::new(audio_buffer.capacity() as u64, *audio_buffer.spec());
                sample_buffer.copy_interleaved_ref(audio_buffer);
                samples.extend_from_slice(sample_buffer.samples());
            }
            Err(DecodeError::DecodeError(_)) => continue,
            Err(error) => return Err(Box::new(error)),
        }
    }

    if samples.is_empty() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "aucun échantillon audio décodé").into(),
        );
    }

    Ok(DecodedAudio {
        sample_rate: prepared.sample_rate,
        channels: prepared.channels,
        samples,
    })
}

/// Nombre de frames par fenêtre d'énergie lors de l'analyse d'intensité.
const LEVEL_WINDOW_FRAMES: u32 = 2048;

/// Résultat de l'analyse d'une piste.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineAnalysis {
    /// Intensité (0.0..=1.0) de segments régulièrement répartis sur la piste.
    pub levels: Vec<f32>,
    /// Durée réellement décodée. Utile quand l'en-tête du fichier n'en donne
    /// pas (MP3 sans en-tête Xing) : sans durée, la barre ne peut pas seek.
    pub duration: Duration,
}

/// Calcule `count` niveaux d'intensité (0.0..=1.0) répartis sur toute la piste,
/// pour la barre de progression « intensité ».
///
/// Même calcul que la version Python (`get_timeline_levels`) : on fait la
/// moyenne des valeurs absolues des canaux, puis la valeur efficace (RMS) de
/// chaque segment, normalisée par le segment le plus fort.
///
/// On ne connaît pas toujours la durée à l'avance (certains MP3), donc on
/// stocke d'abord l'énergie de petites fenêtres de taille fixe, puis on les
/// regroupe en `count` segments une fois le fichier entièrement lu.
///
/// Quand la durée est connue, `on_partial` reçoit régulièrement les niveaux
/// déjà calculés (les segments pas encore atteints valent 0) : la barre se
/// remplit pendant l'analyse au lieu d'attendre la fin du décodage.
///
/// Les pistes de CD ne passent pas par là (voir `cd::cd_levels`) : relire le
/// disque en plus de la lecture le ferait tourner à pleine vitesse.
pub fn analyze_timeline_levels(
    path: &Path,
    count: usize,
    cancel: &AtomicBool,
    mut on_partial: impl FnMut(&[f32]),
) -> AudioResult<TimelineAnalysis> {
    if count == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "aucun segment demandé").into());
    }
    if cd::is_cd_path(path) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "pas d'analyse préalable pour un CD",
        )
        .into());
    }
    let mut prepared = prepare_audio_file(path)?;
    let channels = usize::from(prepared.channels);
    let expected_windows = prepared.duration.map(|duration| {
        ((duration.as_secs_f64() * f64::from(prepared.sample_rate))
            / f64::from(LEVEL_WINDOW_FRAMES))
        .ceil()
        .max(1.0) as usize
    });
    let mut last_partial = Instant::now();
    let mut windows: Vec<(f64, u32)> = Vec::new();
    let mut current = (0.0_f64, 0_u32);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "analyse annulée").into());
        }
        let packet = match prepared.format.next_packet() {
            Ok(packet) => packet,
            Err(DecodeError::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                break;
            }
            // Fin de fichier « sale » (tag en fin de MP3…) : si on a déjà décodé
            // de l'audio, on garde ce qu'on a au lieu de tout perdre.
            Err(_) if !windows.is_empty() => break,
            Err(error) => return Err(Box::new(error)),
        };
        if packet.track_id() != prepared.track_id {
            continue;
        }
        match prepared.decoder.decode(&packet) {
            Ok(audio_buffer) => {
                let mut sample_buffer =
                    SampleBuffer::<f32>::new(audio_buffer.capacity() as u64, *audio_buffer.spec());
                sample_buffer.copy_interleaved_ref(audio_buffer);
                for frame in sample_buffer.samples().chunks_exact(channels) {
                    let mono =
                        frame.iter().map(|sample| sample.abs()).sum::<f32>() / channels as f32;
                    current.0 += f64::from(mono * mono);
                    current.1 += 1;
                    if current.1 == LEVEL_WINDOW_FRAMES {
                        windows.push(current);
                        current = (0.0, 0);
                    }
                }
            }
            Err(DecodeError::DecodeError(_)) => continue,
            Err(error) => return Err(Box::new(error)),
        }
        if let Some(total) = expected_windows {
            if !windows.is_empty() && last_partial.elapsed() >= Duration::from_millis(150) {
                on_partial(&bucket_levels(&windows, total.max(windows.len()), count));
                last_partial = Instant::now();
            }
        }
    }
    if current.1 > 0 {
        windows.push(current);
    }
    if windows.is_empty() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "aucun échantillon audio décodé").into(),
        );
    }
    let total_frames: u64 = windows.iter().map(|window| u64::from(window.1)).sum();
    Ok(TimelineAnalysis {
        levels: bucket_levels(&windows, windows.len(), count),
        duration: Duration::from_secs_f64(total_frames as f64 / f64::from(prepared.sample_rate)),
    })
}

/// Regroupe des fenêtres `(somme des carrés, nombre de frames)` en `count`
/// niveaux RMS normalisés par le plus fort. `total_windows` est le nombre de
/// fenêtres de la piste entière : s'il dépasse `windows.len()` (analyse en
/// cours), les segments pas encore atteints valent 0.
fn bucket_levels(windows: &[(f64, u32)], total_windows: usize, count: usize) -> Vec<f32> {
    let available = windows.len();
    let mut levels: Vec<f32> = (0..count)
        .map(|bucket| {
            let start = bucket * total_windows / count;
            let end = ((bucket + 1) * total_windows / count).max(start + 1);
            if start >= available {
                return 0.0;
            }
            let (energy, frames) = windows[start..end.min(available)]
                .iter()
                .fold((0.0_f64, 0_u64), |(energy, frames), window| {
                    (energy + window.0, frames + u64::from(window.1))
                });
            if frames == 0 {
                0.0
            } else {
                (energy / frames as f64).sqrt() as f32
            }
        })
        .collect();
    let peak = levels.iter().copied().fold(1e-6_f32, f32::max);
    for level in &mut levels {
        *level = (*level / peak).clamp(0.0, 1.0);
    }
    levels
}

fn decode_to_ring(
    mut prepared: PreparedDecoder,
    target_rate: u32,
    mut producer: Producer<[f32; 6]>,
    stop: &AtomicBool,
    spatial_config: &RwLock<SpatialConfig>,
    equalizer_config: &RwLock<EqualizerConfig>,
) -> AudioResult<()> {
    let mut resampler = StreamingResampler::new(prepared.sample_rate, target_rate)?;
    let mut spatial_processor = SpatialProcessor::new(prepared.sample_rate);
    let mut equalizer_processor = EqualizerProcessor::new(prepared.sample_rate);
    let mut decoded_samples = false;
    let mut seek_target_ts = prepared.seek_target_ts;
    let time_base = prepared.time_base;
    let source_rate = prepared.sample_rate;
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }

        let packet = match prepared.format.next_packet() {
            Ok(packet) => packet,
            Err(DecodeError::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                if !decoded_samples {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "aucun échantillon audio décodé",
                    )
                    .into());
                }
                resampler.finish(&mut producer, stop);
                return Ok(());
            }
            Err(error) => return Err(Box::new(error)),
        };
        if packet.track_id() != prepared.track_id {
            continue;
        }

        match prepared.decoder.decode(&packet) {
            Ok(audio_buffer) => {
                if audio_buffer.spec().rate != prepared.sample_rate
                    || audio_buffer.spec().channels.count() != usize::from(prepared.channels)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "les paramètres audio changent au milieu du fichier",
                    )
                    .into());
                }
                let mut sample_buffer =
                    SampleBuffer::<f32>::new(audio_buffer.capacity() as u64, *audio_buffer.spec());
                sample_buffer.copy_interleaved_ref(audio_buffer);
                let samples = sample_buffer.samples();
                let channels = usize::from(prepared.channels);
                let skip_frames = if let Some(target_ts) = seek_target_ts {
                    if packet.dur() > 0 && target_ts >= packet.ts().saturating_add(packet.dur()) {
                        continue;
                    }
                    seek_target_ts = None;
                    timestamp_delta_to_frames(
                        target_ts.saturating_sub(packet.ts()),
                        time_base,
                        source_rate,
                    )
                } else {
                    0
                };
                let mut frames = Vec::with_capacity(samples.len() / channels);
                let config = spatial_config
                    .read()
                    .map_err(|_| io::Error::other("configuration spatiale empoisonnée"))?
                    .clone();
                let eq_config = equalizer_config
                    .read()
                    .map_err(|_| io::Error::other("configuration de l’égaliseur empoisonnée"))?
                    .clone();
                equalizer_processor.update_config(&eq_config);
                for input in samples.chunks_exact(channels).skip(skip_frames) {
                    if channels == 6 {
                        frames.push(spatial_processor.process(input, &config));
                    } else {
                        let stereo = match input {
                            [mono] => [*mono, *mono],
                            [left, right] => [*left, *right],
                            _ => unreachable!("le nombre de canaux a été validé"),
                        };
                        let equalized = equalizer_processor.process_frame(stereo);
                        frames.push(spatial_processor.process(&equalized, &config));
                    }
                }
                decoded_samples |= !frames.is_empty();
                resampler.push_input(&frames, &mut producer, stop);
            }
            Err(DecodeError::DecodeError(_)) => continue,
            Err(error) => return Err(Box::new(error)),
        }
    }
}

fn timestamp_delta_to_frames(delta: u64, time_base: TimeBase, sample_rate: u32) -> usize {
    let time = time_base.calc_time(delta);
    let frames = (time.seconds as f64 + time.frac) * f64::from(sample_rate);
    frames.floor().min(usize::MAX as f64) as usize
}

struct StreamingResampler {
    pending: Vec<[f32; 6]>,
    source_position: f64,
    source_step: f64,
}

impl StreamingResampler {
    fn new(source_rate: u32, target_rate: u32) -> io::Result<Self> {
        if source_rate == 0 || target_rate == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "fréquence audio invalide",
            ));
        }
        Ok(Self {
            pending: Vec::new(),
            source_position: 0.0,
            source_step: f64::from(source_rate) / f64::from(target_rate),
        })
    }

    fn push_input(
        &mut self,
        frames: &[[f32; 6]],
        producer: &mut Producer<[f32; 6]>,
        stop: &AtomicBool,
    ) {
        self.pending.extend_from_slice(frames);
        self.drain(producer, stop, false);
    }

    fn finish(&mut self, producer: &mut Producer<[f32; 6]>, stop: &AtomicBool) {
        self.drain(producer, stop, true);
    }

    fn drain(&mut self, producer: &mut Producer<[f32; 6]>, stop: &AtomicBool, final_chunk: bool) {
        while !stop.load(Ordering::Acquire) {
            let first = self.source_position.floor() as usize;
            if first >= self.pending.len() || (!final_chunk && first + 1 >= self.pending.len()) {
                break;
            }
            let second = (first + 1).min(self.pending.len() - 1);
            let fraction = (self.source_position - first as f64) as f32;
            let mut frame = [0.0; 6];
            for (channel, sample) in frame.iter_mut().enumerate() {
                let start = self.pending[first][channel];
                let end = self.pending[second][channel];
                *sample = start + (end - start) * fraction;
            }
            if !push_frame(producer, frame, stop) {
                break;
            }
            self.source_position += self.source_step;
        }

        let consumed =
            (self.source_position.floor() as usize).min(self.pending.len().saturating_sub(1));
        if consumed > 0 {
            self.pending.drain(..consumed);
            self.source_position -= consumed as f64;
        }
    }
}

fn push_frame(producer: &mut Producer<[f32; 6]>, mut frame: [f32; 6], stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        match producer.push(frame) {
            Ok(()) => return true,
            Err(rtrb::PushError::Full(value)) => {
                frame = value;
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[cfg(test)]
fn to_surround_frame(input: &[f32]) -> [f32; 6] {
    let mut output = [0.0; 6];
    match input {
        [mono] => {
            output[SurroundChannel::FrontLeft as usize] = *mono;
            output[SurroundChannel::FrontRight as usize] = *mono;
        }
        [left, right] => {
            output[SurroundChannel::FrontLeft as usize] = *left;
            output[SurroundChannel::FrontRight as usize] = *right;
        }
        [front_left, front_right, center, lfe, surround_left, surround_right] => {
            output = [
                *front_left,
                *front_right,
                *center,
                *lfe,
                *surround_left,
                *surround_right,
            ];
        }
        _ => {}
    }
    output
}

pub fn map_frame_to_output(input: &[f32], output: &mut [f32], volume: f32) {
    output.fill(0.0);
    if input.is_empty() || output.is_empty() {
        return;
    }
    let volume = if volume.is_finite() {
        volume.clamp(0.0, MAX_MASTER_VOLUME)
    } else {
        0.0
    };

    match input.len() {
        1 => {
            output[SurroundChannel::FrontLeft as usize] = input[0] * volume;
            if output.len() > 1 {
                output[SurroundChannel::FrontRight as usize] = input[0] * volume;
            }
        }
        2 if output.len() == 1 => {
            output[0] = (input[0] + input[1]) * 0.5 * volume;
        }
        2 => {
            output[SurroundChannel::FrontLeft as usize] = input[0] * volume;
            output[SurroundChannel::FrontRight as usize] = input[1] * volume;
        }
        6 if output.len() == 1 => {
            let mono = (input[0] + input[1]) * 0.5
                + input[2] * 0.707
                + input[3] * 0.5
                + (input[4] + input[5]) * 0.707;
            output[0] = mono.clamp(-1.0, 1.0) * volume;
        }
        6 if output.len() == 2 => {
            let left = input[SurroundChannel::FrontLeft as usize]
                + input[SurroundChannel::Center as usize] * 0.707
                + input[SurroundChannel::Lfe as usize] * 0.5
                + input[SurroundChannel::SurroundLeft as usize] * 0.707;
            let right = input[SurroundChannel::FrontRight as usize]
                + input[SurroundChannel::Center as usize] * 0.707
                + input[SurroundChannel::Lfe as usize] * 0.5
                + input[SurroundChannel::SurroundRight as usize] * 0.707;
            output[0] = left.clamp(-1.0, 1.0) * volume;
            output[1] = right.clamp(-1.0, 1.0) * volume;
        }
        6 => {
            for (output_channel, input_sample) in output.iter_mut().zip(input.iter()) {
                *output_channel = input_sample * volume;
            }
        }
        _ => {}
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut consumer: Consumer<[f32; 6]>,
    playback: Arc<PlaybackState>,
    visual_tap: Arc<VisualTap>,
    error_sender: Sender<String>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let output_channels = usize::from(config.channels);
    let mut cursor = playback.frame_position.load(Ordering::Relaxed);
    device.build_output_stream(
        config,
        move |output: &mut [T], _| {
            let volume = f32::from_bits(playback.volume_bits.load(Ordering::Relaxed));
            let paused = playback.paused.load(Ordering::Relaxed);
            for frame in output.chunks_mut(output_channels) {
                frame.fill(T::from_sample(0.0));
                if paused {
                    continue;
                }
                match consumer.pop() {
                    Ok(input_frame) => {
                        // Mélange mono avant volume, comme la version Python.
                        let left = input_frame[SurroundChannel::FrontLeft as usize];
                        let right = input_frame[SurroundChannel::FrontRight as usize];
                        visual_tap.push((left + right) * 0.5);
                        let mut mapped = [0.0; 8];
                        let mapped_len = frame.len().min(mapped.len());
                        map_frame_to_output(&input_frame, &mut mapped[..mapped_len], volume);
                        for (sample, value) in frame.iter_mut().zip(mapped) {
                            *sample = T::from_sample(value);
                        }
                        cursor += 1;
                    }
                    Err(_) => {
                        if playback.decoder_finished.load(Ordering::Acquire) {
                            playback.ended.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
            playback.frame_position.store(cursor, Ordering::Relaxed);
        },
        move |error| {
            let _ = error_sender.send(error.to_string());
        },
        None,
    )
}

fn build_stream_for_format(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sample_format: SampleFormat,
    consumer: Consumer<[f32; 6]>,
    playback: Arc<PlaybackState>,
    visual_tap: Arc<VisualTap>,
    error_sender: Sender<String>,
) -> AudioResult<cpal::Stream> {
    macro_rules! build {
        ($sample_type:ty) => {
            build_stream::<$sample_type>(
                device,
                config,
                consumer,
                playback,
                visual_tap,
                error_sender,
            )?
        };
    }

    let stream = match sample_format {
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I24 => build!(cpal::I24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U24 => build!(cpal::U24),
        SampleFormat::U32 => build!(u32),
        SampleFormat::U64 => build!(u64),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        unsupported => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("format d’échantillon CPAL non pris en charge : {unsupported}"),
            )
            .into());
        }
    };
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::{
        analyze_timeline_levels, bucket_levels, decode_audio_source, decode_to_ring,
        map_frame_to_output, position_to_output_frame, prepare_audio_source, push_frame,
        seek_prepared_decoder, to_surround_frame, EqualizerConfig, EqualizerMode,
        EqualizerProcessor, SpatialConfig, SpatialProcessor, StreamingResampler, SurroundChannel,
    };
    use rtrb::RingBuffer;
    use std::io::Cursor;
    use std::sync::atomic::AtomicBool;
    use std::sync::RwLock;
    use std::time::Duration;
    use symphonia::core::probe::Hint;

    #[test]
    fn resumed_position_does_not_round_past_the_last_output_frame() {
        let last_frame_position = Duration::from_secs(2) - Duration::from_nanos(1);

        assert_eq!(
            position_to_output_frame(Duration::from_secs(1), 44_100),
            44_100
        );
        assert_eq!(
            position_to_output_frame(last_frame_position, 44_100),
            88_199
        );
    }

    #[test]
    fn decodes_stereo_pcm_wave_samples() {
        let wav = stereo_wave(&[16_384, -16_384, 8_192, -8_192], 44_100);
        let prepared =
            prepare_audio_source(Box::new(Cursor::new(wav.clone())), &Hint::new()).unwrap();
        assert_eq!(
            prepared.duration,
            Some(Duration::from_secs_f64(2.0 / 44_100.0))
        );
        let decoded = decode_audio_source(Box::new(Cursor::new(wav)), &Hint::new()).unwrap();

        assert_eq!(decoded.sample_rate, 44_100);
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.frame_count(), 2);
        assert!((decoded.samples[0] - 0.5).abs() < 0.001);
        assert!((decoded.samples[1] + 0.5).abs() < 0.001);
    }

    #[test]
    fn streams_decoded_wave_frames_into_the_bounded_buffer() {
        let wav = stereo_wave(&[16_384, -16_384, 8_192, -8_192], 44_100);
        let prepared = prepare_audio_source(Box::new(Cursor::new(wav)), &Hint::new()).unwrap();
        let (producer, mut consumer) = RingBuffer::new(8);
        let stop = AtomicBool::new(false);
        let spatial_config = RwLock::new(SpatialConfig::default());
        let equalizer_config = RwLock::new(EqualizerConfig::default());

        decode_to_ring(
            prepared,
            44_100,
            producer,
            &stop,
            &spatial_config,
            &equalizer_config,
        )
        .unwrap();
        let output: Vec<[f32; 6]> = std::iter::from_fn(|| consumer.pop().ok()).collect();

        assert_eq!(output.len(), 2);
        assert!((output[0][SurroundChannel::FrontLeft as usize] - 0.5).abs() < 0.001);
        assert!((output[0][SurroundChannel::FrontRight as usize] + 0.5).abs() < 0.001);
        assert_eq!(output[0][SurroundChannel::Center as usize], 0.0);
    }

    #[test]
    fn seeks_to_the_requested_sample_without_emitting_earlier_audio() {
        let target_frame = 44_100;
        let mut samples = vec![0; (target_frame + 2) * 2];
        samples[target_frame * 2] = 16_384;
        samples[target_frame * 2 + 1] = -16_384;
        let wav = stereo_wave(&samples, 44_100);
        let mut prepared = prepare_audio_source(Box::new(Cursor::new(wav)), &Hint::new()).unwrap();
        seek_prepared_decoder(&mut prepared, Duration::from_secs(1)).unwrap();
        let (producer, mut consumer) = RingBuffer::new(target_frame + 4);
        decode_to_ring(
            prepared,
            44_100,
            producer,
            &AtomicBool::new(false),
            &RwLock::new(SpatialConfig::default()),
            &RwLock::new(EqualizerConfig::default()),
        )
        .unwrap();

        let first = consumer.pop().unwrap();
        assert!((first[SurroundChannel::FrontLeft as usize] - 0.5).abs() < 0.001);
        assert!((first[SurroundChannel::FrontRight as usize] + 0.5).abs() < 0.001);
    }

    #[test]
    fn maps_stereo_to_front_channels_in_six_channel_order() {
        let mut output = [1.0; 6];
        map_frame_to_output(&[0.5, -0.25], &mut output, 0.5);

        assert_eq!(output[SurroundChannel::FrontLeft as usize], 0.25);
        assert_eq!(output[SurroundChannel::FrontRight as usize], -0.125);
        assert_eq!(output[SurroundChannel::Center as usize], 0.0);
        assert_eq!(output[SurroundChannel::Lfe as usize], 0.0);
        assert_eq!(output[SurroundChannel::SurroundLeft as usize], 0.0);
        assert_eq!(output[SurroundChannel::SurroundRight as usize], 0.0);
    }

    #[test]
    fn applies_python_volume_boost_above_unity_gain() {
        let mut output = [0.0; 2];
        map_frame_to_output(&[0.5, 0.25], &mut output, 1.25);

        assert_eq!(output, [0.625, 0.3125]);
    }

    #[test]
    fn maps_six_channel_audio_in_fl_fr_c_lfe_sl_sr_order() {
        let input = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        let mut output = [0.0; 6];
        map_frame_to_output(&input, &mut output, 1.0);

        assert_eq!(output, input);
    }

    #[test]
    fn downmixes_six_channels_to_stereo_without_clipping() {
        let mut output = [0.0; 2];
        map_frame_to_output(&[1.0; 6], &mut output, 1.0);

        assert_eq!(output, [1.0, 1.0]);
    }

    #[test]
    fn phase_mode_keeps_in_phase_audio_at_the_front() {
        let config = SpatialConfig {
            phase_to_surround: true,
            phase_rear_blend: 1.0,
            mix_to_lfe: false,
            ..SpatialConfig::default()
        };
        let mut processor = SpatialProcessor::new(44_100);

        let output = processor.process(&[1.0, 1.0], &config);

        assert_eq!(output[SurroundChannel::FrontLeft as usize], 1.0);
        assert_eq!(output[SurroundChannel::FrontRight as usize], 1.0);
        assert_eq!(output[SurroundChannel::SurroundLeft as usize], 0.0);
        assert_eq!(output[SurroundChannel::SurroundRight as usize], 0.0);
    }

    #[test]
    fn phase_mode_routes_out_of_phase_audio_to_surrounds() {
        let config = SpatialConfig {
            phase_to_surround: true,
            phase_rear_blend: 1.0,
            mix_to_lfe: false,
            ..SpatialConfig::default()
        };
        let mut processor = SpatialProcessor::new(44_100);

        let output = processor.process(&[1.0, -1.0], &config);

        assert_eq!(output[SurroundChannel::FrontLeft as usize], 0.0);
        assert_eq!(output[SurroundChannel::FrontRight as usize], 0.0);
        assert_eq!(output[SurroundChannel::SurroundLeft as usize], 0.8);
        assert_eq!(output[SurroundChannel::SurroundRight as usize], -0.8);
    }

    #[test]
    fn orbital_rotation_starts_left_at_front_and_right_at_rear() {
        let config = SpatialConfig {
            rotation_enabled: true,
            rotation_spread: 0.0,
            mix_to_lfe: false,
            ..SpatialConfig::default()
        };
        let mut left_processor = SpatialProcessor::new(48_000);
        let mut right_processor = SpatialProcessor::new(48_000);

        let left_output = left_processor.process(&[1.0, 0.0], &config);
        let right_output = right_processor.process(&[0.0, 1.0], &config);

        assert_eq!(left_output[SurroundChannel::FrontLeft as usize], 1.0);
        assert_eq!(right_output[SurroundChannel::SurroundRight as usize], 1.0);
    }

    #[test]
    fn orbital_rotation_spread_controls_adjacent_speaker_energy() {
        let focused_config = SpatialConfig {
            rotation_enabled: true,
            rotation_spread: 0.0,
            mix_to_lfe: false,
            ..SpatialConfig::default()
        };
        let broad_config = SpatialConfig {
            rotation_spread: 1.0,
            ..focused_config.clone()
        };
        let mut focused_processor = SpatialProcessor::new(48_000);
        let mut broad_processor = SpatialProcessor::new(48_000);

        let focused = focused_processor.process(&[1.0, 0.0], &focused_config);
        let broad = broad_processor.process(&[1.0, 0.0], &broad_config);

        assert!(
            broad[SurroundChannel::FrontRight as usize]
                > focused[SurroundChannel::FrontRight as usize] * 100.0
        );
    }

    #[test]
    fn orbital_rotation_advances_at_the_configured_rate() {
        let config = SpatialConfig {
            rotation_enabled: true,
            rotation_speed: 1.0,
            rotation_spread: 1.0,
            mix_to_lfe: false,
            ..SpatialConfig::default()
        };
        let mut processor = SpatialProcessor::new(4);
        processor.process(&[1.0, 0.0], &config);

        let output = processor.process(&[1.0, 0.0], &config);

        assert!((output[SurroundChannel::FrontRight as usize] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn orbital_rotation_keeps_center_and_lfe_paths_unchanged() {
        let static_config = SpatialConfig {
            gain_c: 0.5,
            gain_lfe: 1.0,
            lfe_gain: 1.0,
            ..SpatialConfig::default()
        };
        let rotating_config = SpatialConfig {
            rotation_enabled: true,
            ..static_config.clone()
        };
        let mut static_processor = SpatialProcessor::new(48_000);
        let mut rotating_processor = SpatialProcessor::new(48_000);

        let static_output = static_processor.process(&[0.5, 0.5], &static_config);
        let rotating_output = rotating_processor.process(&[0.5, 0.5], &rotating_config);

        assert_eq!(
            rotating_output[SurroundChannel::Center as usize],
            static_output[SurroundChannel::Center as usize]
        );
        assert_eq!(
            rotating_output[SurroundChannel::Lfe as usize],
            static_output[SurroundChannel::Lfe as usize]
        );
    }

    #[test]
    fn disabling_front_copy_mutes_static_surrounds() {
        let config = SpatialConfig {
            double_front_to_surround: false,
            mix_to_lfe: false,
            ..SpatialConfig::default()
        };
        let mut processor = SpatialProcessor::new(44_100);

        let output = processor.process(&[0.5, 0.5], &config);

        assert_eq!(output[SurroundChannel::SurroundLeft as usize], 0.0);
        assert_eq!(output[SurroundChannel::SurroundRight as usize], 0.0);
    }

    #[test]
    fn lfe_filter_output_does_not_depend_on_phase_routing() {
        let phase_config = SpatialConfig {
            phase_to_surround: true,
            gain_lfe: 1.0,
            lfe_gain: 1.0,
            ..SpatialConfig::default()
        };
        let mut direct_config = phase_config.clone();
        direct_config.phase_to_surround = false;
        let mut phase_processor = SpatialProcessor::new(44_100);
        let mut direct_processor = SpatialProcessor::new(44_100);
        let phase_output = phase_processor.process(&[0.5, 0.5], &phase_config);
        let direct_output = direct_processor.process(&[0.5, 0.5], &direct_config);

        assert_eq!(
            phase_output[SurroundChannel::Lfe as usize],
            direct_output[SurroundChannel::Lfe as usize]
        );
    }

    #[test]
    fn preserves_native_six_channel_input_with_default_gains() {
        let config = SpatialConfig::default();
        let mut processor = SpatialProcessor::new(48_000);
        let input = [0.1, -0.2, 0.3, -0.4, 0.5, -0.6];

        assert_eq!(processor.process(&input, &config), input);
    }

    #[test]
    fn rejects_invalid_spatial_configuration() {
        let engine = super::AudioEngine::new();
        let config = SpatialConfig {
            gain_fl: 3.0,
            ..SpatialConfig::default()
        };

        assert!(engine.set_spatial_config(config).is_err());
    }

    #[test]
    fn rejects_invalid_rotation_parameters() {
        let engine = super::AudioEngine::new();
        let config = SpatialConfig {
            rotation_speed: 2.1,
            ..SpatialConfig::default()
        };

        assert!(engine.set_spatial_config(config).is_err());
    }

    #[test]
    fn zero_gain_equalizer_is_transparent() {
        let config = EqualizerConfig {
            frequencies: vec![80.0, 1000.0],
            gains: vec![0.0, 0.0],
            ..EqualizerConfig::default()
        };
        let mut processor = EqualizerProcessor::new(48_000);
        processor.update_config(&config);

        for sample in [-0.75, -0.1, 0.0, 0.4, 0.99] {
            assert_eq!(
                processor.process_frame([sample, -sample]),
                [sample, -sample]
            );
        }
    }

    #[test]
    fn equalizer_boost_applies_headroom_and_free_mode_uses_free_bands() {
        let config = EqualizerConfig {
            frequencies: vec![1000.0],
            gains: vec![0.0],
            free_frequencies: vec![1000.0],
            free_gains: vec![12.0],
            mode: EqualizerMode::Free,
            ..EqualizerConfig::default()
        };
        let mut processor = EqualizerProcessor::new(48_000);
        processor.update_config(&config);
        assert!(processor.headroom_gain < 1.0);

        let mut peak = 0.0_f32;
        for frame in 0..48_000 {
            let sample = (2.0 * std::f32::consts::PI * 1000.0 * frame as f32 / 48_000.0).sin();
            let output = processor.process_frame([sample, sample]);
            assert!(output[0].is_finite());
            peak = peak.max(output[0].abs());
        }
        assert!(peak < 1.0);
        assert!(peak > 0.8);
    }

    #[test]
    fn equalizer_keeps_filter_state_across_packet_boundaries() {
        let config = EqualizerConfig {
            frequencies: vec![500.0],
            gains: vec![6.0],
            ..EqualizerConfig::default()
        };
        let input: Vec<_> = (0..256)
            .map(|frame| {
                let sample = (frame as f32 * 0.071).sin() * 0.2;
                [sample, -sample]
            })
            .collect();
        let mut whole_processor = EqualizerProcessor::new(44_100);
        whole_processor.update_config(&config);
        let whole: Vec<_> = input
            .iter()
            .copied()
            .map(|frame| whole_processor.process_frame(frame))
            .collect();

        let mut packet_processor = EqualizerProcessor::new(44_100);
        let mut packetized = Vec::new();
        for packet in input.chunks(37) {
            packet_processor.update_config(&config);
            packetized.extend(
                packet
                    .iter()
                    .copied()
                    .map(|frame| packet_processor.process_frame(frame)),
            );
        }
        assert_eq!(packetized, whole);
    }

    #[test]
    fn rejects_invalid_equalizer_configuration() {
        let engine = super::AudioEngine::new();
        let config = EqualizerConfig {
            frequencies: vec![100.0],
            gains: vec![],
            ..EqualizerConfig::default()
        };

        assert!(engine.set_equalizer_config(config).is_err());
    }

    #[test]
    fn streaming_resampler_interpolates_across_packet_boundary() {
        let (mut producer, mut consumer) = RingBuffer::new(16);
        let stop = AtomicBool::new(false);
        let mut resampler = StreamingResampler::new(2, 4).unwrap();
        let input = [
            to_surround_frame(&[0.0, 0.0]),
            to_surround_frame(&[1.0, 1.0]),
        ];

        resampler.push_input(&input, &mut producer, &stop);
        resampler.finish(&mut producer, &stop);
        let output: Vec<f32> = std::iter::from_fn(|| consumer.pop().ok())
            .map(|frame| frame[SurroundChannel::FrontLeft as usize])
            .collect();

        assert_eq!(output, [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn bounded_buffer_producer_stops_promptly_when_cancelled() {
        let (mut producer, _consumer) = RingBuffer::new(1);
        let stop = AtomicBool::new(false);
        assert!(push_frame(&mut producer, [0.0; 6], &stop));
        stop.store(true, std::sync::atomic::Ordering::Release);

        assert!(!push_frame(&mut producer, [1.0; 6], &stop));
    }

    #[test]
    fn bucket_levels_normalizes_rms_by_the_loudest_segment() {
        // 4 fenêtres : silence, faible, fort, faible -> 2 segments.
        let windows = [(0.0, 100), (100.0, 100), (400.0, 100), (100.0, 100)];
        let levels = bucket_levels(&windows, windows.len(), 2);
        assert_eq!(levels.len(), 2);
        // segment 0 : sqrt(100/200)=0.707 ; segment 1 : sqrt(500/200)=1.58 (max)
        assert!((levels[1] - 1.0).abs() < 1e-6);
        assert!((levels[0] - (0.5_f32).sqrt() / 2.5_f32.sqrt()).abs() < 1e-4);
    }

    #[test]
    fn video_audio_is_decoded_through_ffmpeg_from_the_requested_position() {
        if crate::video::FfmpegTools::locate().is_none() {
            eprintln!("ffmpeg absent : test ignoré");
            return;
        }
        let path =
            std::env::temp_dir().join(format!("solarsound-engine-{}.mp4", std::process::id()));
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x64:rate=10:duration=3",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=3",
                "-c:a",
                "aac",
                "-c:v",
                "libx264",
                "-shortest",
            ])
            .arg(&path)
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !made {
            return;
        }
        let from_start = super::decode_audio_file(&path).expect("décodage");
        let prepared =
            super::prepare_audio_file_at(&path, Duration::from_secs(1)).expect("préparation");
        let _ = std::fs::remove_file(&path);
        assert!(prepared.positioned);
        assert_eq!((prepared.channels, prepared.sample_rate), (2, 48_000));
        assert!(prepared.duration.is_none());
        let seconds = from_start.samples.len() as f64 / 2.0 / 48_000.0;
        assert!((seconds - 3.0).abs() < 0.2, "{seconds} s décodées");
    }

    #[test]
    fn spatial_config_round_trips_through_the_session_json() {
        let config = SpatialConfig {
            gain_fl: 0.5,
            gain_c: 1.5,
            double_front_to_surround: false,
            phase_to_surround: true,
            lfe_low_pass_hz: 120.0,
            mix_mono: true,
            rotation_enabled: true,
            rotation_speed: 0.75,
            ..SpatialConfig::default()
        };
        let restored = SpatialConfig::from_session_json(&config.to_session_json());
        assert_eq!(restored, config);
    }

    #[test]
    fn spatial_config_from_session_uses_defaults_and_limits() {
        // Session vide (objet `{}` par défaut) : configuration par défaut.
        assert_eq!(
            SpatialConfig::from_session_json(&serde_json::json!({})),
            SpatialConfig::default()
        );
        assert_eq!(
            SpatialConfig::from_session_json(&serde_json::json!(null)),
            SpatialConfig::default()
        );
        // Valeurs hors limites ramenées dans les limites, mauvais types ignorés.
        let config = SpatialConfig::from_session_json(&serde_json::json!({
            "gain_fl": 9.0,
            "surround_blend": -3.0,
            "lfe_low_pass_hz": 0.0,
            "mix_to_lfe": "oui",
        }));
        assert_eq!(config.gain_fl, 2.0);
        assert_eq!(config.surround_blend, 0.0);
        assert_eq!(config.lfe_low_pass_hz, 20.0);
        assert!(config.mix_to_lfe);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn partial_levels_leave_unreached_segments_at_zero() {
        // 2 fenêtres lues sur 8 attendues, 4 segments : seul le 1er est connu.
        let levels = bucket_levels(&[(4.0, 4), (4.0, 4)], 8, 4);
        assert_eq!(levels, vec![1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn bucket_levels_handles_fewer_windows_than_segments() {
        let levels = bucket_levels(&[(4.0, 4)], 1, 8);
        assert_eq!(levels.len(), 8);
        assert!(levels.iter().all(|level| (*level - 1.0).abs() < 1e-6));
    }

    #[test]
    fn timeline_levels_follow_the_loudness_of_a_wave_file() {
        // 1 s de quasi-silence puis 1 s fort, à 8 kHz stéréo.
        let mut samples = Vec::new();
        for _ in 0..8_000 {
            samples.extend_from_slice(&[100_i16, -100]);
        }
        for _ in 0..8_000 {
            samples.extend_from_slice(&[20_000_i16, -20_000]);
        }
        let path =
            std::env::temp_dir().join(format!("solarsound-levels-{}.wav", std::process::id()));
        std::fs::write(&path, stereo_wave(&samples, 8_000)).expect("écriture");
        let levels = analyze_timeline_levels(&path, 10, &AtomicBool::new(false), |_| {});
        let _ = std::fs::remove_file(&path);
        let analysis = levels.expect("analyse");
        assert!((analysis.duration.as_secs_f64() - 2.0).abs() < 0.01);
        let levels = analysis.levels;
        assert_eq!(levels.len(), 10);
        assert!(levels[..4].iter().all(|level| *level < 0.05));
        assert!(levels[6..].iter().all(|level| *level > 0.95));
    }

    #[test]
    fn timeline_analysis_can_be_cancelled() {
        let path = std::env::temp_dir().join(format!(
            "solarsound-levels-cancel-{}.wav",
            std::process::id()
        ));
        std::fs::write(&path, stereo_wave(&[1_000_i16; 4_000], 8_000)).expect("écriture");
        let result = analyze_timeline_levels(&path, 10, &AtomicBool::new(true), |_| {});
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }

    #[test]
    fn decodes_a_cd_track_exposed_as_a_wave_source() {
        let (rip, _) = crate::cd::tests::fake_track(30);
        let mut hint = Hint::new();
        hint.with_extension("wav");
        let prepared = prepare_audio_source(Box::new(rip.source()), &hint).expect("préparation");
        assert_eq!(prepared.sample_rate, 44_100);
        assert_eq!(prepared.channels, 2);
        // 30 secteurs = 0,4 s ; la durée vient de l'en-tête WAV.
        let duration = prepared.duration.expect("durée connue");
        assert!((duration.as_secs_f64() - 0.4).abs() < 0.001);

        // Le seek précis fonctionne comme pour un fichier WAV.
        let mut seeked = prepare_audio_source(Box::new(rip.source()), &hint).expect("préparation");
        seek_prepared_decoder(&mut seeked, Duration::from_millis(200)).expect("seek");
        assert!(seeked.seek_target_ts.is_some());
    }

    fn stereo_wave(samples: &[i16], sample_rate: u32) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let byte_rate = sample_rate * 2 * 2;
        let block_align = 2_u16 * 2;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }
}

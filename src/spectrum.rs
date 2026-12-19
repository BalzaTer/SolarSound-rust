//! Analyse spectrale pour l'animation solaire (port de
//! `AudioEngine.get_visual_levels` de la version Python).
//!
//! Chaîne complète :
//!   1. 4096 derniers échantillons mono (le « tap » du moteur audio) ;
//!   2. fenêtre de Hann, pour que le bord du bloc ne crée pas de fausses raies ;
//!   3. FFT → amplitude de chaque fréquence ;
//!   4. regroupement en `n_bands` bandes espacées en LOGARITHME de 40 Hz à
//!      16 kHz : c'est l'échelle de l'oreille (une octave = une même largeur),
//!      donc graves à gauche, aigus à droite, sans que les graves soient écrasés ;
//!   5. gain automatique + courbe « punchy » → niveaux entre 0 et 1.

use std::f32::consts::PI;

/// Taille du bloc analysé. Plus il est grand, plus les graves sont précis :
/// résolution = fréquence d'échantillonnage / taille (≈ 10,8 Hz à 44,1 kHz).
pub const WINDOW_SIZE: usize = 4096;

const F_MIN: f32 = 40.0;
const F_MAX: f32 = 16_000.0;
/// Les mêmes réglages que Python (`0.45`, `1.9`, plage du volume 0,4 → 1,6).
const CURVE_EXPONENT: f32 = 0.45;
const SENSITIVITY: f32 = 1.9;

/// FFT « radix-2 » (Cooley-Tukey) sur place. `re.len()` doit être une puissance
/// de 2. Principe : on sépare les indices pairs et impairs, on calcule deux FFT
/// deux fois plus petites, puis on les recombine avec des « papillons ». Au lieu
/// de récurser, on remet d'abord les échantillons en ordre « bit-reversed »,
/// puis on remonte étage par étage (blocs de 2, 4, 8… points).
pub fn fft_in_place(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    assert!(n.is_power_of_two() && im.len() == n);

    // Permutation bit-reversed : l'indice 0b001 échange sa place avec 0b100…
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut size = 2;
    while size <= n {
        let half = size / 2;
        // Rotation élémentaire de cet étage : e^(-2πi / size).
        let angle = -2.0 * PI / size as f32;
        let (step_im, step_re) = angle.sin_cos();
        for start in (0..n).step_by(size) {
            let (mut w_re, mut w_im) = (1.0_f32, 0.0_f32);
            for k in 0..half {
                let (a, b) = (start + k, start + k + half);
                // t = w × élément[b]  (multiplication de deux complexes)
                let t_re = w_re * re[b] - w_im * im[b];
                let t_im = w_re * im[b] + w_im * re[b];
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                // w ← w × step
                let next_re = w_re * step_re - w_im * step_im;
                w_im = w_re * step_im + w_im * step_re;
                w_re = next_re;
            }
        }
        size *= 2;
    }
}

/// Interpolation linéaire, bornée aux extrémités (`numpy.interp`).
fn interpolate(x: f32, xs_step: f32, ys: &[f32]) -> f32 {
    let position = (x / xs_step).max(0.0);
    let index = position.floor() as usize;
    if index + 1 >= ys.len() {
        return ys[ys.len() - 1];
    }
    let fraction = position - index as f32;
    ys[index] * (1.0 - fraction) + ys[index + 1] * fraction
}

pub struct SpectrumAnalyzer {
    n_bands: usize,
    /// Fenêtre de Hann, calculée une seule fois.
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    magnitudes: Vec<f32>,
    /// Pic glissant pour le gain automatique : monte tout de suite, redescend
    /// vite, afin de s'adapter au niveau de chaque morceau.
    peak: f32,
}

impl SpectrumAnalyzer {
    pub fn new(n_bands: usize) -> Self {
        let window = (0..WINDOW_SIZE)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / WINDOW_SIZE as f32).cos())
            .collect();
        Self {
            n_bands,
            window,
            re: vec![0.0; WINDOW_SIZE],
            im: vec![0.0; WINDOW_SIZE],
            magnitudes: vec![0.0; WINDOW_SIZE / 2 + 1],
            peak: 1e-3,
        }
    }

    pub fn n_bands(&self) -> usize {
        self.n_bands
    }

    /// `samples` : les `WINDOW_SIZE` derniers échantillons mono, du plus ancien
    /// au plus récent. `master_volume` : le gain du volume principal — plus on
    /// monte le volume, plus l'animation est ample.
    pub fn analyze(&mut self, samples: &[f32], sample_rate: u32, master_volume: f32) -> Vec<f32> {
        if samples.len() < WINDOW_SIZE || sample_rate == 0 {
            return vec![0.0; self.n_bands];
        }
        for (i, sample) in samples[samples.len() - WINDOW_SIZE..].iter().enumerate() {
            self.re[i] = sample * self.window[i];
            self.im[i] = 0.0;
        }
        fft_in_place(&mut self.re, &mut self.im);
        // Entrée réelle ⇒ spectre symétrique : seule la moitié basse est utile.
        for (k, magnitude) in self.magnitudes.iter_mut().enumerate() {
            *magnitude = self.re[k].hypot(self.im[k]);
        }

        let sr = sample_rate as f32;
        let bin_hz = sr / WINDOW_SIZE as f32;
        let f_max = F_MAX.min(sr / 2.0);

        // Bande i : de F_MIN·r^i à F_MIN·r^(i+1), avec r = (f_max/F_MIN)^(1/n).
        // On lit le spectre à la fréquence centrale (moyenne géométrique des
        // bords). On INTERPOLE plutôt que de moyenner : à gauche, une bande est
        // plus étroite qu'un « bin » de FFT et n'en contiendrait aucun (→ trou).
        let ratio = (f_max / F_MIN).powf(1.0 / self.n_bands as f32);
        let mut raw: Vec<f32> = (0..self.n_bands)
            .map(|band| {
                let low = F_MIN * ratio.powi(band as i32);
                let center = (low * low * ratio).sqrt();
                interpolate(center, bin_hz, &self.magnitudes)
            })
            .collect();

        let current_max = raw.iter().copied().fold(0.0_f32, f32::max);
        if current_max > self.peak {
            self.peak = current_max;
        } else {
            self.peak = self.peak * 0.94 + current_max * 0.06;
        }
        let peak = self.peak.max(1e-3);

        let volume_factor = master_volume.clamp(0.4, 1.6);
        for level in &mut raw {
            let punchy = (*level / peak).clamp(0.0, 1.0).powf(CURVE_EXPONENT);
            *level = (punchy * SENSITIVITY * volume_factor).clamp(0.0, 1.0);
        }
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frequency: f32, sample_rate: u32) -> Vec<f32> {
        (0..WINDOW_SIZE)
            .map(|i| (2.0 * PI * frequency * i as f32 / sample_rate as f32).sin() * 0.5)
            .collect()
    }

    fn loudest_band(levels: &[f32]) -> usize {
        levels
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(0, |(index, _)| index)
    }

    #[test]
    fn fft_finds_the_frequency_of_a_sine() {
        let n = 1024;
        let mut re: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 50.0 * i as f32 / n as f32).sin())
            .collect();
        let mut im = vec![0.0; n];
        fft_in_place(&mut re, &mut im);
        let bin = (0..n / 2)
            .max_by(|a, b| re[*a].hypot(im[*a]).total_cmp(&re[*b].hypot(im[*b])))
            .unwrap();
        assert_eq!(bin, 50);
        // Un sinus d'amplitude 1 donne n/2 dans son bin.
        assert!((re[50].hypot(im[50]) - n as f32 / 2.0).abs() < 1.0);
    }

    #[test]
    fn bass_is_on_the_left_and_treble_on_the_right() {
        let mut positions = Vec::new();
        for frequency in [60.0, 250.0, 1_000.0, 4_000.0, 12_000.0] {
            let mut analyzer = SpectrumAnalyzer::new(100);
            let levels = analyzer.analyze(&sine(frequency, 44_100), 44_100, 1.0);
            positions.push(loudest_band(&levels));
        }
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{positions:?}"
        );
        // Position théorique sur l'axe log 40 Hz → 16 kHz (400× d'écart).
        // Les graves sont décalés de quelques bandes : la FFT n'a qu'un point
        // tous les ~10,8 Hz, ce qui pèse lourd entre 40 et 60 Hz.
        for (frequency, position) in [60.0_f32, 250.0, 1_000.0, 4_000.0, 12_000.0]
            .into_iter()
            .zip(&positions)
        {
            let expected = 100.0 * (frequency / 40.0).ln() / 400.0_f32.ln();
            let tolerance = if frequency < 100.0 { 4.0 } else { 2.0 };
            assert!(
                (*position as f32 - expected).abs() <= tolerance,
                "{frequency} Hz : bande {position}, attendue ~{expected:.0}"
            );
        }
    }

    #[test]
    fn silence_gives_zero_and_loud_gives_a_tall_peak() {
        let mut analyzer = SpectrumAnalyzer::new(100);
        let silence = analyzer.analyze(&vec![0.0; WINDOW_SIZE], 44_100, 1.0);
        assert!(silence.iter().all(|level| *level == 0.0));
        let tone = analyzer.analyze(&sine(440.0, 44_100), 44_100, 1.0);
        assert!(tone.iter().copied().fold(0.0, f32::max) > 0.99);
        // Moins d'un bloc complet : rien à analyser.
        assert!(analyzer
            .analyze(&[0.5; 100], 44_100, 1.0)
            .iter()
            .all(|l| *l == 0.0));
    }
}

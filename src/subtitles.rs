//! Sous-titres SRT / WebVTT : analyse et recherche de la réplique à afficher.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start: Duration,
    pub end: Duration,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Subtitles {
    cues: Vec<SubtitleCue>,
}

/// « 00:01:02,500 », « 00:01:02.500 » ou « 01:02.500 » (WebVTT sans heures).
fn parse_timestamp(text: &str) -> Option<Duration> {
    let text = text.trim().replace(',', ".");
    let parts: Vec<&str> = text.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [hours, minutes, seconds] => (
            hours.parse::<f64>().ok()?,
            minutes.parse::<f64>().ok()?,
            seconds.parse::<f64>().ok()?,
        ),
        [minutes, seconds] => (
            0.0,
            minutes.parse::<f64>().ok()?,
            seconds.parse::<f64>().ok()?,
        ),
        _ => return None,
    };
    let total = hours * 3600.0 + minutes * 60.0 + seconds;
    (total >= 0.0).then(|| Duration::from_secs_f64(total))
}

/// Retire les balises `<i>…</i>` et les codes de style `{\an8}`.
fn strip_markup(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut in_tag, mut in_brace) = (false, false);
    for character in line.chars() {
        match character {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            '{' => in_brace = true,
            '}' if in_brace => in_brace = false,
            _ if in_tag || in_brace => {}
            _ => out.push(character),
        }
    }
    out.trim().to_owned()
}

impl Subtitles {
    pub fn parse(text: &str) -> Self {
        let text = text
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        let mut cues = Vec::new();
        for block in text.split("\n\n") {
            let mut lines = block
                .lines()
                .map(str::trim_end)
                .skip_while(|line| line.trim().is_empty());
            let mut timing = None;
            let mut body: Vec<String> = Vec::new();
            for line in lines.by_ref() {
                if timing.is_none() {
                    if let Some((start, end)) = line.split_once("-->") {
                        // WebVTT ajoute des réglages après l'heure de fin.
                        let end = end.split_whitespace().next().unwrap_or("");
                        timing = parse_timestamp(start).zip(parse_timestamp(end));
                    }
                    // sinon : numéro de réplique, « WEBVTT », identifiant…
                } else {
                    let cleaned = strip_markup(line);
                    if !cleaned.is_empty() {
                        body.push(cleaned);
                    }
                }
            }
            if let Some((start, end)) = timing {
                if !body.is_empty() && end > start {
                    cues.push(SubtitleCue {
                        start,
                        end,
                        text: body.join("\n"),
                    });
                }
            }
        }
        cues.sort_by_key(|cue| cue.start);
        Self { cues }
    }

    /// Lit un fichier ; UTF-8, sinon Windows-1252/Latin-1 (fréquent en SRT).
    pub fn load(path: &Path) -> io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => error
                .into_bytes()
                .iter()
                .map(|&byte| char::from(byte))
                .collect(),
        };
        Ok(Self::parse(&text))
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    /// Réplique à afficher à l'instant `time` (la plus récente en cas de chevauchement).
    pub fn text_at(&self, time: Duration) -> Option<&str> {
        let after = self.cues.partition_point(|cue| cue.start <= time);
        self.cues[..after]
            .iter()
            .rev()
            .take(8)
            .find(|cue| time < cue.end)
            .map(|cue| cue.text.as_str())
    }
}

/// Fichier de sous-titres posé à côté de la vidéo (`film.srt`, `film.vtt`).
pub fn sibling_subtitle_path(video: &Path) -> Option<PathBuf> {
    ["srt", "vtt"]
        .iter()
        .map(|extension| video.with_extension(extension))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "\u{feff}1\r\n00:00:01,000 --> 00:00:03,500\r\nBonjour <i>toi</i>\r\n{\\an8}Deuxième ligne\r\n\r\n\
        2\r\n00:00:03,000 --> 00:00:04,000\r\nChevauchement\r\n\r\n3\r\n00:01:00,250 --> 00:01:02,000\r\nTard\r\n";

    #[test]
    fn parses_srt_with_markup_bom_and_crlf() {
        let subtitles = Subtitles::parse(SRT);
        assert_eq!(subtitles.len(), 3);
        assert_eq!(
            subtitles.text_at(Duration::from_millis(1500)),
            Some("Bonjour toi\nDeuxième ligne")
        );
        assert_eq!(subtitles.text_at(Duration::from_millis(500)), None);
        assert_eq!(
            subtitles.text_at(Duration::from_secs_f64(60.25)),
            Some("Tard")
        );
        assert_eq!(subtitles.text_at(Duration::from_secs(62)), None);
    }

    #[test]
    fn overlapping_cues_show_the_most_recent_then_fall_back() {
        let subtitles = Subtitles::parse(SRT);
        assert_eq!(
            subtitles.text_at(Duration::from_millis(3200)),
            Some("Chevauchement")
        );
        // Après la fin de la 2e réplique (4 s), plus rien : la 1re finissait à 3,5 s.
        assert_eq!(subtitles.text_at(Duration::from_millis(4100)), None);
        // La 2e est encore affichée à 3,6 s, la 1re est terminée.
        assert_eq!(
            subtitles.text_at(Duration::from_millis(3600)),
            Some("Chevauchement")
        );
    }

    #[test]
    fn parses_webvtt_without_hours_and_with_settings() {
        let vtt = "WEBVTT\n\nintro\n01:02.500 --> 01:04.000 align:start\nSalut\n";
        let subtitles = Subtitles::parse(vtt);
        assert_eq!(subtitles.text_at(Duration::from_secs(63)), Some("Salut"));
        assert!(Subtitles::parse("n'importe quoi").is_empty());
    }

    #[test]
    fn loads_latin1_files_and_finds_the_sibling_file() {
        let folder = std::env::temp_dir().join(format!("solarsound-subs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let video = folder.join("film.mp4");
        let srt = folder.join("film.srt");
        std::fs::write(
            &srt,
            b"1\n00:00:00,000 --> 00:00:02,000\nCaf\xe9 cr\xe8me\n",
        )
        .unwrap();
        assert_eq!(sibling_subtitle_path(&video), Some(srt.clone()));
        let subtitles = Subtitles::load(&srt).unwrap();
        assert_eq!(
            subtitles.text_at(Duration::from_secs(1)),
            Some("Café crème")
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
